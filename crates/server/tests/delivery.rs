//! Channel delivery end to end: real MLS groups from the shared core,
//! ordered and forwarded by the server, against a real PostgreSQL.
//!
//! Set MOOSE_TEST_DATABASE_URL as tests/gateway.rs says.

mod common;

use common::sets::{item, library, new_set, open_set, per_channel, publishing, send};
use common::unanswered::{founded_on, told, ways};
use common::*;

// -- Helpers ----------------------------------------------------------------

fn text(body: &str) -> pb::Content {
    pb::Content {
        kind: Some(pb::content::Kind::Text(pb::Text {
            thread: 0,
            thread_hash: vec![],
            title: String::new(),
            body: body.into(),
            ..Default::default()
        })),
    }
}

fn body(opened: &moose_e2ee::encryption::Opened) -> String {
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
        });
        self.request(request).await.map(|r| match r {
            Reply::Ok(_) => (),
            other => panic!("unexpected reply {other:?}"),
        })
    }

    async fn claim_package(&mut self, device: &PublicKey) -> Result<Vec<u8>, pb::Error> {
        let request = Request::ClaimKeyPackage(pb::ClaimKeyPackage {
            device_key: device.to_vec(),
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
            group: 0,
            channel,
            from_epoch,
            limit: 0,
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
            payment: None,
            attach_secrets: vec![],
            pins: false,
            thread: 0,
            channel,
            epoch,
            envelope,
            control,
            send_id: vec![],
            attachments: vec![],
            wake: None,
            ..Default::default()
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
            payment: None,
            attach_secrets: vec![],
            pins: false,
            thread: 0,
            channel,
            epoch,
            envelope,
            control: false,
            send_id,
            attachments: vec![],
            wake: None,
            ..Default::default()
        });
        self.request(request).await.map(|r| match r {
            Reply::MessageAccepted(m) => m,
            other => panic!("unexpected reply {other:?}"),
        })
    }

    async fn welcome(&mut self, channel: u64, epoch: u64) -> Result<pb::Welcome, pb::Error> {
        let request = Request::GetWelcome(pb::GetWelcome {
            group: 0,
            open: false,
            channel,
            epoch,
        });
        self.request(request).await.map(|r| match r {
            Reply::Welcome(w) => w,
            other => panic!("unexpected reply {other:?}"),
        })
    }

    async fn history(&mut self, channel: u64) -> Result<Vec<pb::StoredMessage>, pb::Error> {
        let request = Request::GetHistory(pb::GetHistory {
            ids: vec![],
            pins: false,
            thread: 0,
            channel,
            before: 0,
            limit: 0,
            ..Default::default()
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
        unreadable_at: None,
        group: 0,
        channel,
        epoch: group.epoch(),
        commit: commit.commit,
        welcome: commit.welcome.unwrap_or_default(),
        head_sequence: readers.head.sequence,
        tree: commit.tree.unwrap_or_default(),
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
                ..Default::default()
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
        .join(&welcome.welcome, &welcome.tree, |h: Head| {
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
    // One that stands is kept, and one that doesn't is forgotten.
    let expire = async || {
        moose_server::delivery::expire_claims(&server.pool)
            .await
            .unwrap();
        let left = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM keyring_answers");
        left.fetch_one(&server.pool).await
    };
    assert_eq!(expire().await.unwrap(), 1);
    let err = owner_client.claim_keyring(general, id).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::AlreadyDone);
    sqlx::query("UPDATE keyring_answers SET claimed_at = now() - interval '6 minutes'")
        .execute(&server.pool)
        .await
        .unwrap();
    assert_eq!(expire().await.unwrap(), 0);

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
                ..Default::default()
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
            unreadable_at: None,
            group: 0,
            channel: general,
            epoch: 0,
            commit: commit.commit,
            welcome: vec![],
            head_sequence: general,
            tree: vec![],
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
    let (server, owner, mut owner_client) = founded_per_channel().await;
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
            unreadable_at: None,
            group: 0,
            channel,
            epoch: 0,
            commit,
            welcome: vec![],
            head_sequence: head,
            tree: vec![],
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
    for table in ["messages", "group_commits"] {
        assert_eq!(per_channel(table, channels[0]).await, 1, "{table} kept");
    }
    assert_eq!(per_channel("group_commits", channels[1]).await, 0);
    // The newest message of all leaves its place, so that its number stays
    // known as given.
    let left: Vec<(Vec<u8>, bool)> = sqlx::query_as(
        "SELECT envelope, deleted_hash IS NOT NULL FROM messages WHERE channel = $1",
    )
    .bind(channels[1] as i64)
    .fetch_all(&server.pool)
    .await
    .unwrap();
    assert_eq!(left, [(vec![], true)]);
    // A deleted channel's group row stays, so its name never starts a
    // group at an epoch already used.
    assert_eq!(per_channel("groups", channels[1]).await, 1, "groups kept");
    let packages = "SELECT count(*) FROM key_packages WHERE device_key = $1";
    assert_eq!(count(packages, carol.device.public().to_vec()).await, 0);
    assert_eq!(count(packages, owner.device.public().to_vec()).await, 1);
}

/// A channel whose group the owner started, at epoch 1; returns the
/// channel, the owner's device and group, and the head it was made under.
async fn channel_with_group(owner: &Person, client: &mut Client) -> (u64, Device, Group, u64) {
    let general = pb::CreateChannel {
        name: "general".into(),
        ..Default::default()
    };
    channel_made_with_group(owner, client, general).await
}

/// As [`channel_with_group`], of the channel `made`.
async fn channel_made_with_group(
    owner: &Person,
    client: &mut Client,
    made: pb::CreateChannel,
) -> (u64, Device, Group, u64) {
    let channel = client
        .submit_change(&owner.identity, Change::CreateChannel(made))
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
        // Longer than it takes to open all the connections, on a busy machine
        // too: the first to be closed gives its place to one more.
        c.large_reply_timeout = std::time::Duration::from_secs(15);
        c.slowest_link_bytes_per_second = u64::MAX;
    })
    .await;
    let (channel, me, mut group, head) = channel_with_group(&owner, &mut owner_client).await;
    // A commit adding a device whose package the server handed out for
    // the owner's own device, with a large tree beside its welcome (the
    // server never reads the tree), so the owner's ask for the welcome
    // has a large answer.
    let stranger = Person::new();
    let stranger_device = device(&stranger);
    let package = stranger_device.key_package().unwrap();
    let mut forged = readers_at(&owner_client.entries().await.unwrap(), channel, head);
    forged.head.sequence += 1;
    forged
        .devices
        .insert(stranger.device.public(), stranger.identity.public());
    let adding = me
        .reconcile(
            &mut group,
            &forged,
            &|d| (*d == stranger.device.public()).then(|| package.clone()),
            false,
        )
        .unwrap()
        .unwrap();
    group.discard_own_commit(&me).unwrap();
    sqlx::query(
        "INSERT INTO claimed_key_packages (space, device_key, reference) VALUES (0, $1, $2)",
    )
    .bind(owner.device.public().as_bytes().as_slice())
    .bind(moose_core::encryption::key_package_ref(&package).unwrap())
    .execute(&server.app.pool)
    .await
    .unwrap();
    owner_client
        .commit(pb::SubmitCommit {
            unreadable_at: None,
            group: 0,
            channel,
            epoch: 1,
            commit: adding.commit,
            welcome: adding.welcome.unwrap(),
            head_sequence: head,
            tree: vec![0; 14 * 1024 * 1024],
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
            group: 0,
            open: false,
            channel,
            epoch: 1,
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
    let given_back = async {
        while server.app.replies.free_large_replies() < 16 {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(60), given_back)
        .await
        .expect("connections that read nothing are closed");
    assert!(server.app.replies.no_member_awaits_a_large_reply());
    drop(stalled);
}

#[tokio::test]
async fn someone_who_is_no_member_is_refused_without_waiting_for_a_large_reply_slot() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, ..) = channel_with_group(&owner, &mut owner_client).await;
    // Every slot is taken.
    let _all = server.app.replies.hold_large_replies(16).await;
    let stranger = Person::new();
    let (mut stranger_client, _) = Client::login(&server, &stranger).await;
    let asked = stranger_client.request(Request::GetWelcome(pb::GetWelcome {
        group: 0,
        open: false,
        channel,
        epoch: 0,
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
    sqlx::query("UPDATE groups SET epoch = 4 WHERE channel = $1")
        .bind(i64::try_from(channel).unwrap())
        .execute(&server.pool)
        .await
        .unwrap();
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
    let budget = moose_server::delivery::STORE_BUDGET_BYTES as usize;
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
            unreadable_at: None,
            group: 0,
            channel,
            epoch: group.epoch(),
            commit: commit.commit,
            welcome,
            head_sequence: head,
            tree: vec![],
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
    let max = moose_server::delivery::MAX_ENVELOPE_BYTES;
    let err = owner_client
        .send(general, 0, vec![0; max + 1])
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::TooLarge);
    let err = owner_client.send(general, 0, vec![]).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::Malformed);
    let package_max = moose_server::delivery::MAX_KEY_PACKAGE_BYTES;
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
                sealed_nickname: Default::default(),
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
    // Ranked as any change is, among the devices that can add her: not
    // hers, which no group holds yet.
    assert_eq!(announced.ranked, vec![owner.device.public().to_vec()]);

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

    // Where nobody could add her by the one she had, as after weeks away, the
    // next is news again, though not as often as she likes.
    for again in 1..=5 {
        sqlx::query("UPDATE key_packages SET package = '\\x00' WHERE last_resort")
            .execute(&server.pool)
            .await
            .unwrap();
        alice_client
            .publish_with_last_resort(vec![], b"none".to_vec())
            .await
            .unwrap();
        no_group_behind(&mut owner_client).await;
        alice_client
            .publish_with_last_resort(vec![], alice_device.last_resort_key_package().unwrap())
            .await
            .unwrap();
        if again == 5 {
            no_group_behind(&mut owner_client).await;
            continue;
        }
        owner_client
            .event_where(|e| match e {
                pb::event::Event::GroupBehind(b) => Some(b),
                _ => None,
            })
            .await;
    }
}

#[tokio::test]
async fn a_set_with_a_last_resort_package_replaces_what_the_device_published_before() {
    let (_server, owner, mut owner_client) = founded().await;
    let me = owner.device.public();
    owner_client
        .publish_with_last_resort(vec![vec![1], vec![2]], vec![3])
        .await
        .unwrap();
    // One-time packages alone join those kept.
    owner_client.publish_packages(vec![vec![4]]).await.unwrap();
    assert_eq!(owner_client.claim_package(&me).await.unwrap(), vec![1]);
    // An app that lost its state publishes a whole set: no claim gets one
    // of those before, whose secrets are gone.
    owner_client
        .publish_with_last_resort(vec![vec![5]], vec![6])
        .await
        .unwrap();
    for expected in [vec![5], vec![6], vec![6]] {
        assert_eq!(owner_client.claim_package(&me).await.unwrap(), expected);
    }
}

#[tokio::test]
async fn a_join_listing_another_members_device_leaves_that_devices_packages() {
    let (server, owner, mut owner_client) = founded().await;
    owner_client
        .submit_change(&owner.identity, invite(b"welcome"))
        .await;
    let me = owner.device.public();
    owner_client
        .publish_with_last_resort(vec![vec![1]], vec![2])
        .await
        .unwrap();
    // Mallory's document certifies the owner's device as one of theirs.
    let mallory = Person::new();
    let document = sign_document(
        &mallory.identity,
        &DocumentContent {
            recovery: mallory.recovery.public(),
            address: Address::parse("mallory@home.example").unwrap(),
            display_name: "Mallory".into(),
            devices: [mallory.device.public(), me]
                .map(|d| issue_device_certificate(&mallory.identity, d, "Laptop", 1))
                .to_vec(),
            revoked: vec![],
            version: 1,
        },
    );
    let (mut client, _) = Client::login(&server, &mallory).await;
    let mut joining = join(&mallory, b"welcome");
    let Change::Join(j) = &mut joining else {
        unreachable!()
    };
    j.identity_document = Some(document);
    let entry = client.entry(&mallory.identity, joining).await;
    client.submit(entry).await.unwrap();
    for expected in [vec![1], vec![2]] {
        assert_eq!(owner_client.claim_package(&me).await.unwrap(), expected);
    }
}

#[tokio::test]
async fn a_member_claims_only_its_share_of_a_devices_one_time_packages() {
    let (server, owner, mut owner_client) = founded().await;
    owner_client
        .submit_change(&owner.identity, invite(b"welcome"))
        .await;
    let alice = Person::new();
    let (mut alice_client, _) = Client::login(&server, &alice).await;
    let entry = alice_client
        .entry(&alice.identity, join(&alice, b"welcome"))
        .await;
    alice_client.submit(entry).await.unwrap();
    let alice_device = device(&alice);
    let packages: Vec<Vec<u8>> = (0..10)
        .map(|_| alice_device.key_package().unwrap())
        .collect();
    let last_resort = alice_device.last_resort_key_package().unwrap();
    alice_client
        .publish_with_last_resort(packages.clone(), last_resort.clone())
        .await
        .unwrap();

    let mut claimed = Vec::new();
    for _ in 0..6 {
        claimed.push(
            owner_client
                .claim_package(&alice.device.public())
                .await
                .unwrap(),
        );
    }
    let mut expected = packages[..4].to_vec();
    expected.extend([last_resort.clone(), last_resort]);
    assert_eq!(
        claimed, expected,
        "four one-time packages, then the last-resort one"
    );
    // Another member's share is its own.
    assert_eq!(
        alice_client
            .claim_package(&alice.device.public())
            .await
            .unwrap(),
        packages[4]
    );
}

#[tokio::test]
async fn claims_at_once_from_one_member_take_only_its_share_of_one_time_packages() {
    let (server, owner, mut owner_client) = founded().await;
    owner_client
        .submit_change(&owner.identity, invite(b"welcome"))
        .await;
    let alice = Person::new();
    let (mut alice_client, _) = Client::login(&server, &alice).await;
    let entry = alice_client
        .entry(&alice.identity, join(&alice, b"welcome"))
        .await;
    alice_client.submit(entry).await.unwrap();
    let alice_device = device(&alice);
    let packages: Vec<Vec<u8>> = (0..10)
        .map(|_| alice_device.key_package().unwrap())
        .collect();
    let last_resort = alice_device.last_resort_key_package().unwrap();
    alice_client
        .publish_with_last_resort(packages.clone(), last_resort.clone())
        .await
        .unwrap();

    // Twelve claims at once, each on its own connection of the owner's.
    let mut clients = Vec::new();
    for _ in 0..12 {
        clients.push(Client::login(&server, &owner).await.0);
    }
    let device_key = alice.device.public();
    let claimed = futures_util::future::join_all(
        clients
            .iter_mut()
            .map(|client| client.claim_package(&device_key)),
    )
    .await;
    let one_time = claimed
        .into_iter()
        .map(Result::unwrap)
        .filter(|package| packages.contains(package))
        .count();
    assert_eq!(
        one_time,
        moose_server::delivery::ONE_TIME_CLAIMS_PER_CLAIMER as usize,
        "one identity's claims at once take its share of one-time packages, no more"
    );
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
        unreadable_at: None,
        group: 0,
        channel,
        epoch,
        commit,
        welcome: vec![],
        head_sequence: readers.head.sequence,
        tree: vec![],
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

/// A change being stored in one conversation holds up nobody elsewhere,
/// however long it takes.
#[tokio::test]
async fn a_conversation_that_waits_for_its_change_holds_up_no_other() {
    let (server, owner, mut elsewhere) = founded().await;
    let (general, _me, group, _head) = channel_with_group(&owner, &mut elsewhere).await;
    let epoch = group.epoch();
    make_home_account(&server, &owner, "owner").await;
    let (mut busy, _) = Client::login(&server, &owner).await;
    let space = busy.create_space(pb::SpaceKind::Group).await.unwrap();
    busy.open_space(space).await.unwrap();
    busy.submit(found_conversation(&owner, pb::SpaceKind::Group))
        .await
        .unwrap();
    let (channel, _me, group, _head) = channel_with_group(&owner, &mut busy).await;
    // Its group is held, as while a change to it is stored.
    let mut change = server.pool.begin().await.unwrap();
    sqlx::query("SELECT epoch FROM groups WHERE space = $1 AND channel = $2 FOR UPDATE")
        .bind(space as i64)
        .bind(channel as i64)
        .execute(&mut *change)
        .await
        .unwrap();
    let waiting = tokio::spawn(async move {
        let epoch = group.epoch();
        busy.send(channel, epoch, vec![0xAB; 64]).await
    });
    let waits = "SELECT EXISTS (SELECT 1 FROM pg_stat_activity
                 WHERE datname = current_database() AND wait_event_type = 'Lock')";
    while !sqlx::query_scalar::<_, bool>(waits)
        .fetch_one(&server.pool)
        .await
        .unwrap()
    {
        assert!(!waiting.is_finished(), "the change held nothing up");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let sent = elsewhere.send(general, epoch, vec![0xAB; 64]);
    tokio::time::timeout(std::time::Duration::from_secs(5), sent)
        .await
        .expect("a message in the community waited for the conversation")
        .unwrap();
    assert!(!waiting.is_finished());
    change.commit().await.unwrap();
    waiting.await.unwrap().unwrap();
}

// -- Attachments ------------------------------------------------------------

use moose_core::attachment;
use sha2::{Digest, Sha256};

/// A file sealed as an app seals it, with its read secret.
struct File {
    sealed: Vec<u8>,
    secret: [u8; 32],
}

impl File {
    fn of(plain: &[u8]) -> Self {
        let secret: [u8; 32] = moose_server::random_bytes();
        Self {
            sealed: attachment::seal(&[3; 32], plain),
            secret,
        }
    }

    fn create(&self, channel: u64) -> pb::CreateUpload {
        pb::CreateUpload {
            payment: None,
            channel,
            size: self.sealed.len() as u64,
            read_hash: Sha256::digest(self.secret).to_vec(),
            set: Vec::new(),
            list: false,
        }
    }

    fn secret(&self) -> String {
        use base64::Engine as _;
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(self.secret)
    }
}

impl Client {
    async fn create_upload(&mut self, c: pb::CreateUpload) -> Result<pb::UploadReady, pb::Error> {
        self.request(Request::CreateUpload(c))
            .await
            .map(|r| match r {
                Reply::UploadReady(u) => u,
                other => panic!("unexpected reply {other:?}"),
            })
    }

    async fn remove_upload(&mut self, blob: &[u8]) -> Result<(), pb::Error> {
        self.request(Request::RemoveUpload(pb::RemoveUpload {
            attach_secret: vec![],
            blob: blob.to_vec(),
        }))
        .await
        .map(|_| ())
    }

    async fn send_files(
        &mut self,
        channel: u64,
        epoch: u64,
        files: Vec<Vec<u8>>,
    ) -> Result<u64, pb::Error> {
        self.request(Request::SendMessage(pb::SendMessage {
            payment: None,
            attach_secrets: vec![],
            pins: false,
            thread: 0,
            channel,
            epoch,
            envelope: vec![0xAB; 64],
            control: false,
            send_id: moose_server::random_bytes::<16>().to_vec(),
            attachments: files,
            wake: None,
            ..Default::default()
        }))
        .await
        .map(|r| match r {
            Reply::MessageAccepted(m) => m.id,
            other => panic!("unexpected reply {other:?}"),
        })
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn media_url(server: &TestServer, blob: &[u8]) -> String {
    format!("http://{}/v1/media/{}", server.addr, hex(blob))
}

async fn put(server: &TestServer, ready: &pb::UploadReady, body: Vec<u8>) -> u16 {
    reqwest::Client::new()
        .put(media_url(server, &ready.blob))
        .bearer_auth(&ready.token)
        .body(body)
        .send()
        .await
        .unwrap()
        .status()
        .as_u16()
}

async fn fetch(
    server: &TestServer,
    blob: &[u8],
    secret: &str,
    range: Option<&str>,
) -> (u16, Vec<u8>, reqwest::header::HeaderMap) {
    let mut request = reqwest::Client::new()
        .get(media_url(server, blob))
        .bearer_auth(secret);
    if let Some(range) = range {
        request = request.header("range", range);
    }
    let response = request.send().await.unwrap();
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    (status, response.bytes().await.unwrap().to_vec(), headers)
}

/// Uploads `file` for `channel`, returning its blob id.
async fn uploaded(server: &TestServer, client: &mut Client, channel: u64, file: &File) -> Vec<u8> {
    let ready = client.create_upload(file.create(channel)).await.unwrap();
    assert_eq!(put(server, &ready, file.sealed.clone()).await, 204);
    ready.blob
}

/// PUTs `body` in two halves over a raw connection, running `between`
/// once the server has the first half; returns the answer's status.
async fn put_in_two(
    server: &TestServer,
    ready: &pb::UploadReady,
    body: &[u8],
    between: impl std::future::Future<Output = ()>,
) -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut socket = tokio::net::TcpStream::connect(server.addr).await.unwrap();
    let head = format!(
        "PUT /v1/media/{} HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        hex(&ready.blob),
        ready.token,
        body.len()
    );
    socket.write_all(head.as_bytes()).await.unwrap();
    let (first, rest) = body.split_at(body.len() / 2);
    socket.write_all(first).await.unwrap();
    socket.flush().await.unwrap();
    // The part file holds bytes once the server is reading the body.
    let part = server
        .app
        .config
        .media_dir
        .join(format!("{}.part", hex(&ready.blob)));
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
    while !std::fs::metadata(&part).is_ok_and(|m| m.len() > 0) {
        let now = tokio::time::Instant::now();
        assert!(now < deadline, "the upload never started");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    between.await;
    socket.write_all(rest).await.unwrap();
    let mut answer = String::new();
    socket.read_to_string(&mut answer).await.unwrap();
    answer[9..12].parse().unwrap()
}

/// An app that sends all of a file before it reads the answer, as browsers
/// do, still gets one from a server that couldn't store it. Without one, it
/// takes its own connection for the trouble.
#[tokio::test]
async fn an_upload_the_disk_has_no_place_for_is_told_so() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (server, owner, mut client) = founded().await;
    let (channel, ..) = channel_with_group(&owner, &mut client).await;
    // More than the connection holds by itself.
    let file = File::of(&vec![7; 16_000_000]);
    let ready = client.create_upload(file.create(channel)).await.unwrap();
    let folder = server.app.config.media_dir.clone();
    let away = folder.with_extension("away");
    std::fs::rename(&folder, &away).unwrap();
    let mut socket = tokio::net::TcpStream::connect(server.addr).await.unwrap();
    let head = format!(
        "PUT /v1/media/{} HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        hex(&ready.blob),
        ready.token,
        file.sealed.len()
    );
    socket.write_all(head.as_bytes()).await.unwrap();
    let sent = socket.write_all(&file.sealed).await;
    let mut answer = String::new();
    let read = socket.read_to_string(&mut answer).await;
    std::fs::rename(&away, &folder).unwrap();
    sent.unwrap();
    read.unwrap();
    assert!(answer.contains("couldn't be stored"), "{answer}");
    // Once there is a place for it, the same upload goes through.
    assert_eq!(put(&server, &ready, file.sealed).await, 204);
}

async fn media_bytes(server: &TestServer) -> i64 {
    sqlx::query_scalar("SELECT bytes FROM media_usage")
        .fetch_one(&server.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_file_attached_to_a_message_comes_back_byte_for_byte_to_its_read_secret_alone() {
    let (server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let plain: Vec<u8> = (0..200_000u32).map(|i| (i % 253) as u8).collect();
    let file = File::of(&plain);
    let blob = uploaded(&server, &mut client, channel, &file).await;

    // Not served until a stored message names it.
    assert_eq!(fetch(&server, &blob, &file.secret(), None).await.0, 404);
    client
        .send_files(channel, group.epoch(), vec![blob.clone()])
        .await
        .unwrap();

    let (status, body, headers) = fetch(&server, &blob, &file.secret(), None).await;
    assert_eq!(status, 200);
    assert_eq!(attachment::open(&[3; 32], &body).unwrap(), plain);
    assert_eq!(headers["cache-control"], "no-store");
    assert_eq!(headers["content-type"], "application/octet-stream");
    assert_eq!(headers["access-control-allow-origin"], "*");

    // One range resumes; several get the whole file; past the end is 416.
    let (status, body, headers) =
        fetch(&server, &blob, &file.secret(), Some("bytes=100-199")).await;
    assert_eq!((status, body.as_slice()), (206, &file.sealed[100..200]));
    assert_eq!(
        headers["content-range"],
        format!("bytes 100-199/{}", file.sealed.len()).as_str()
    );
    let (status, body, _) = fetch(&server, &blob, &file.secret(), Some("bytes=0-9, 20-29")).await;
    assert_eq!((status, body.len()), (200, file.sealed.len()));
    let past = format!("bytes={}-", file.sealed.len());
    assert_eq!(
        fetch(&server, &blob, &file.secret(), Some(&past)).await.0,
        416
    );

    // Another secret, none, or another blob's id: the same 404.
    let other = File::of(b"x");
    assert_eq!(fetch(&server, &blob, &other.secret(), None).await.0, 404);
    let (status, _, _) = {
        let response = reqwest::Client::new()
            .get(media_url(&server, &blob))
            .send()
            .await
            .unwrap();
        (response.status().as_u16(), (), ())
    };
    assert_eq!(status, 404);
    assert_eq!(fetch(&server, &[9; 16], &file.secret(), None).await.0, 404);
}

#[tokio::test]
async fn a_file_stops_being_served_when_its_message_is_deleted_and_the_sweep_deletes_it() {
    let (server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let file = File::of(b"a picture");
    let blob = uploaded(&server, &mut client, channel, &file).await;
    let message = client
        .send_files(channel, group.epoch(), vec![blob.clone()])
        .await
        .unwrap();
    assert_eq!(fetch(&server, &blob, &file.secret(), None).await.0, 200);
    let stored = server.app.config.media_dir.join(hex(&blob));
    assert!(stored.exists());

    client
        .submit_change(
            &owner.identity,
            Change::DeleteMessage(pb::DeleteMessage {
                channel,
                message_id: message.to_be_bytes().to_vec(),
            }),
        )
        .await;
    // Gone at once, though its file waits for a sweep, the process's at its
    // start or the one below.
    assert_eq!(fetch(&server, &blob, &file.secret(), None).await.0, 404);
    // Never attached again, even before the sweep.
    let err = client
        .send_files(channel, group.epoch(), vec![blob.clone()])
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotFound);

    server.app.media.sweep(now()).await.unwrap();
    let started = std::time::Instant::now();
    let left = async || {
        let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM blobs")
            .fetch_one(&server.pool)
            .await
            .unwrap();
        (stored.exists(), rows, media_bytes(&server).await)
    };
    while left().await != (false, 0, 0) {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "still there: {:?}",
            left().await
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn the_file_limit_admits_a_file_of_exactly_the_limit_padded_and_refuses_a_byte_more() {
    let (_server, owner, mut client) = founded_with(|c| c.max_file_mb = 1).await;
    let (channel, _me, _group, _) = channel_with_group(&owner, &mut client).await;
    let read_hash = vec![0; 32];
    let at = |size| pb::CreateUpload {
        payment: None,
        channel,
        size,
        read_hash: read_hash.clone(),
        set: Vec::new(),
        list: false,
    };
    client
        .create_upload(at(attachment::sealed_len(attachment::padme(1_000_000))))
        .await
        .unwrap();
    let err = client
        .create_upload(at(attachment::sealed_len(attachment::padme(1_000_000)) + 1))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::TooLarge);
    assert_eq!(err.message, "Files can be up to 1 MB here.");
    // No size, or a read hash that isn't one, is malformed.
    assert_eq!(
        code(&client.create_upload(at(0)).await.unwrap_err()),
        ErrorCode::Malformed
    );
}

#[tokio::test]
async fn an_upload_takes_exactly_its_size_once_with_its_token() {
    let (server, owner, mut client) = founded().await;
    let (channel, _me, _group, _) = channel_with_group(&owner, &mut client).await;
    let file = File::of(&[5; 1000]);
    let dir = &server.app.config.media_dir;
    let files = || std::fs::read_dir(dir).unwrap().count();
    let before = files();
    let ready = client.create_upload(file.create(channel)).await.unwrap();
    let mut longer = file.sealed.clone();
    longer.push(0);
    assert_eq!(put(&server, &ready, longer).await, 413);
    assert_eq!(put(&server, &ready, file.sealed[1..].to_vec()).await, 400);
    let wrong = pb::UploadReady {
        attach_secret: vec![],
        blob: ready.blob.clone(),
        token: "not-the-token".into(),
    };
    assert_eq!(put(&server, &wrong, file.sealed.clone()).await, 401);
    // A cut-off or refused body leaves nothing behind.
    assert_eq!(files(), before);
    assert_eq!(put(&server, &ready, file.sealed.clone()).await, 204);
    assert_eq!(put(&server, &ready, file.sealed.clone()).await, 401);
    assert_eq!(
        std::fs::read(dir.join(hex(&ready.blob))).unwrap(),
        file.sealed
    );
}

#[tokio::test]
async fn an_upload_begun_before_its_account_was_suspended_takes_no_file_meanwhile() {
    use moose_server::operator;
    let (server, owner, mut client) = founded().await;
    let (channel, _me, _group, _) = channel_with_group(&owner, &mut client).await;
    make_home_account(&server, &owner, "owner").await;
    let file = File::of(&[5; 1000]);
    let ready = client.create_upload(file.create(channel)).await.unwrap();
    operator::suspend(&server.pool, "owner").await.unwrap();
    assert_eq!(put(&server, &ready, file.sealed.clone()).await, 403);
    operator::resume(&server.pool, "owner").await.unwrap();
    assert_eq!(put(&server, &ready, file.sealed.clone()).await, 204);
}

#[tokio::test]
async fn attaching_takes_only_ones_own_finished_upload_for_that_channel_never_attached() {
    let (server, owner, mut client) = founded_per_channel().await;
    let (channel, me, mut group, _) = channel_with_group(&owner, &mut client).await;
    let (bob, mut bob_client) = {
        client.submit_change(&owner.identity, invite(b"bob")).await;
        let bob = Person::new();
        let (mut bob_client, _) = Client::login(&server, &bob).await;
        let entry = bob_client.entry(&bob.identity, join(&bob, b"bob")).await;
        bob_client.submit(entry).await.unwrap();
        (bob, bob_client)
    };
    let bob_device = device(&bob);
    bob_client
        .publish_packages(vec![bob_device.key_package().unwrap()])
        .await
        .unwrap();
    let entries = client.entries().await.unwrap();
    let head = entries.len() as u64 - 1;
    let package = client.claim_package(&bob.device.public()).await.unwrap();
    commit_to(
        &mut client,
        &me,
        &mut group,
        channel,
        &readers_at(&entries, channel, head),
        &[(bob.device.public(), package)].into(),
    )
    .await;
    let other_channel = client
        .submit_change(
            &owner.identity,
            Change::CreateChannel(pb::CreateChannel {
                name: "other".into(),
                ..Default::default()
            }),
        )
        .await;
    let epoch = group.epoch();
    let before = client.history(channel).await.unwrap().len();

    let bobs = uploaded(&server, &mut bob_client, channel, &File::of(b"bob's")).await;
    let elsewhere = uploaded(&server, &mut client, other_channel, &File::of(b"o")).await;
    let unfinished = client
        .create_upload(File::of(b"u").create(channel))
        .await
        .unwrap()
        .blob;
    for (what, blob) in [
        ("another member's", bobs.clone()),
        ("another channel's", elsewhere),
        ("unfinished", unfinished),
        ("unknown", vec![7; 16]),
    ] {
        let err = client
            .send_files(channel, epoch, vec![blob])
            .await
            .unwrap_err();
        assert_eq!(code(&err), ErrorCode::NotFound, "{what}");
        assert_eq!(
            err.message,
            "A file didn't finish uploading. Attach it again."
        );
        assert!(err.files_missing, "{what}");
    }
    // Refused messages store nothing.
    assert_eq!(client.history(channel).await.unwrap().len(), before);

    // Bob's own attaches once.
    bob_client
        .send_files(channel, epoch, vec![bobs.clone()])
        .await
        .unwrap();
    let err = bob_client
        .send_files(channel, epoch, vec![bobs.clone()])
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotFound);

    // At most 10, each 16 bytes, none twice.
    let mine = uploaded(&server, &mut client, channel, &File::of(b"m")).await;
    for files in [
        vec![vec![1; 16]; 11],
        vec![mine.clone(), mine.clone()],
        vec![vec![1; 15]],
    ] {
        let err = client.send_files(channel, epoch, files).await.unwrap_err();
        assert_eq!(code(&err), ErrorCode::Malformed);
    }

    // Without Attach Files, Bob neither uploads nor attaches what he had.
    let waiting = uploaded(&server, &mut bob_client, channel, &File::of(b"w")).await;
    client
        .submit_change(
            &owner.identity,
            Change::SetOverwrite(pb::SetOverwrite {
                target: Some(pb::set_overwrite::Target::Channel(channel)),
                subject: Some(pb::set_overwrite::Subject::Role(
                    moose_core::community::EVERYONE,
                )),
                allow: 0,
                deny: moose_core::permissions::Permissions::ATTACH_FILES.0,
            }),
        )
        .await;
    let err = bob_client
        .create_upload(File::of(b"n").create(channel))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    let err = bob_client
        .send_files(channel, epoch, vec![waiting])
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    // Attach Files without Send Messages uploads nothing either.
    client
        .submit_change(
            &owner.identity,
            Change::SetOverwrite(pb::SetOverwrite {
                target: Some(pb::set_overwrite::Target::Channel(channel)),
                subject: Some(pb::set_overwrite::Subject::Role(
                    moose_core::community::EVERYONE,
                )),
                allow: moose_core::permissions::Permissions::ATTACH_FILES.0,
                deny: moose_core::permissions::Permissions::SEND_MESSAGES.0,
            }),
        )
        .await;
    let err = bob_client
        .create_upload(File::of(b"s").create(channel))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
}

#[tokio::test]
async fn an_upload_that_cant_be_moved_into_place_is_a_server_error_and_leaves_no_part_file() {
    let (server, owner, mut client) = founded().await;
    let (channel, _me, _group, _) = channel_with_group(&owner, &mut client).await;
    let file = File::of(b"blocked");
    let ready = client.create_upload(file.create(channel)).await.unwrap();
    // A folder where the blob's file belongs makes the rename fail.
    let dir = &server.app.config.media_dir;
    std::fs::create_dir(dir.join(hex(&ready.blob))).unwrap();
    assert_eq!(put(&server, &ready, file.sealed.clone()).await, 500);
    assert!(!dir.join(format!("{}.part", hex(&ready.blob))).exists());
}

#[tokio::test]
async fn twenty_waiting_uploads_are_the_most_and_removing_one_makes_room() {
    let (server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let file = File::of(b"f");
    let mut readies = vec![];
    for _ in 0..20 {
        readies.push(client.create_upload(file.create(channel)).await.unwrap());
    }
    let blobs: Vec<Vec<u8>> = readies.iter().map(|r| r.blob.clone()).collect();
    let err = client
        .create_upload(file.create(channel))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::RateLimited);
    assert_eq!(err.message, "Send or remove the files you've added first.");
    client.remove_upload(&blobs[0]).await.unwrap();
    // Removing again succeeds again, and frees nothing more.
    client.remove_upload(&blobs[0]).await.unwrap();
    let last = client.create_upload(file.create(channel)).await.unwrap();
    assert_eq!(
        code(
            &client
                .create_upload(file.create(channel))
                .await
                .unwrap_err()
        ),
        ErrorCode::RateLimited
    );
    // A removed upload takes no body, even with its token.
    assert_eq!(put(&server, &readies[0], file.sealed.clone()).await, 401);

    // An attached one, or none at all, is already gone.
    assert_eq!(put(&server, &last, file.sealed.clone()).await, 204);
    client
        .send_files(channel, group.epoch(), vec![last.blob.clone()])
        .await
        .unwrap();
    let err = client.remove_upload(&last.blob).await.unwrap_err();
    assert_eq!(
        (code(&err), err.message.as_str()),
        (ErrorCode::NotFound, "That file is already gone.")
    );
    assert_eq!(
        code(&client.remove_upload(&[4; 16]).await.unwrap_err()),
        ErrorCode::NotFound
    );
    // Attached ones don't count as waiting.
    client.create_upload(file.create(channel)).await.unwrap();
}

#[tokio::test]
async fn the_media_cap_counts_uploads_until_removed_or_swept_and_a_late_upload_lands_nowhere() {
    // A cap of 1 GB with 350 MB files: two fit, a third doesn't. (The
    // hourly allowance, 1 GiB, takes the three started.)
    let (server, owner, mut client) = founded_with(|c| {
        c.media_max_gb = 1;
        c.max_file_mb = 350;
    })
    .await;
    let (channel, _me, _group, _) = channel_with_group(&owner, &mut client).await;
    let big = |n: u8| pb::CreateUpload {
        payment: None,
        channel,
        size: 350_000_000,
        read_hash: vec![n; 32],
        set: Vec::new(),
        list: false,
    };
    let first = client.create_upload(big(1)).await.unwrap();
    let second = client.create_upload(big(2)).await.unwrap();
    let err = client.create_upload(big(3)).await.unwrap_err();
    assert_eq!(
        (code(&err), err.message.as_str()),
        (
            ErrorCode::Unavailable,
            "This server is out of space for files. Ask its owner for more room."
        )
    );
    assert_eq!(media_bytes(&server).await, 700_000_000);

    // Removing one makes room at once.
    client.remove_upload(&first.blob).await.unwrap();
    assert_eq!(media_bytes(&server).await, 350_000_000);
    let third = client.create_upload(big(3)).await.unwrap();

    // A token that lapsed with no upload is taken off by the sweep, and an
    // upload finishing after that lands nowhere.
    sqlx::query("UPDATE blobs SET token_expires = 0 WHERE id = $1")
        .bind(&second.blob)
        .execute(&server.pool)
        .await
        .unwrap();
    server.app.media.sweep(now()).await.unwrap();
    assert_eq!(
        media_bytes(&server).await,
        350_000_000,
        "only the third counts"
    );
    assert_eq!(
        put(&server, &second, vec![0; 1000]).await,
        401,
        "its token lapsed"
    );

    // An upload under way when its blob is marked completes nowhere: half
    // its body arrives, the sweep's mark lands, then the rest.
    let small = File::of(&[6; 5000]);
    let _ = third;
    let late = client.create_upload(small.create(channel)).await.unwrap();
    let status = put_in_two(&server, &late, &small.sealed, async {
        sqlx::query("UPDATE blobs SET doomed = true WHERE id = $1")
            .bind(&late.blob)
            .execute(&server.pool)
            .await
            .unwrap();
    })
    .await;
    assert_eq!(status, 401);
    let dir = &server.app.config.media_dir;
    assert!(!dir.join(hex(&late.blob)).exists());
    assert!(!dir.join(format!("{}.part", hex(&late.blob))).exists());
}

#[tokio::test]
async fn an_upload_left_unattached_is_refused_after_23_hours_and_swept_after_24() {
    let (server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let file = File::of(b"old");
    let blob = uploaded(&server, &mut client, channel, &file).await;
    let started = |seconds_ago: u64| {
        sqlx::query("UPDATE blobs SET created_at = $1 WHERE id = $2")
            .bind((now() - seconds_ago) as i64)
            .bind(blob.clone())
            .execute(&server.pool)
    };
    started(23 * 3600 + 5).await.unwrap();
    let err = client
        .send_files(channel, group.epoch(), vec![blob.clone()])
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotFound);
    // Not yet a day: kept.
    assert_eq!(server.app.media.sweep(now()).await.unwrap(), 0);
    let stored = server.app.config.media_dir.join(hex(&blob));
    assert!(stored.exists());
    started(24 * 3600).await.unwrap();
    // While the clock may be wrong.
    assert_eq!(server.app.media.sweep(0).await.unwrap(), 0);
    assert_eq!(server.app.media.sweep(now()).await.unwrap(), 1);
    assert!(!stored.exists());
    assert_eq!(media_bytes(&server).await, 0);
}

#[tokio::test]
async fn the_server_refuses_to_start_with_a_file_limit_over_the_cap_or_an_unwritable_folder() {
    let over = TestServer::try_start(|c| {
        c.max_file_mb = 2_000;
        c.media_max_gb = 1;
    })
    .await
    .unwrap_err();
    assert!(over.contains("MOOSE_MAX_FILE_MB (2000)"), "{over}");
    // A limit that fits the cap unpadded starts, as it did before padding.
    TestServer::try_start(|c| {
        c.max_file_mb = 999;
        c.media_max_gb = 1;
    })
    .await
    .unwrap();
    let missing = TestServer::try_start(|c| c.media_dir = "/nonexistent/media".into())
        .await
        .unwrap_err();
    assert!(
        missing.contains("MOOSE_MEDIA_DIR (/nonexistent/media"),
        "{missing}"
    );
}

#[tokio::test]
async fn processes_starting_together_on_one_media_folder_all_start() {
    let dir = media_dir();
    let pool = PgPool::connect_lazy("postgres://unused/unused").unwrap();
    for _ in 0..300 {
        let open = || {
            moose_server::media::Media::open(
                pool.clone(),
                dir.clone(),
                100,
                2000,
                20,
                [0; 32],
                None,
            )
        };
        let (a, b) = tokio::join!(tokio::spawn(open()), tokio::spawn(open()));
        a.unwrap().unwrap();
        b.unwrap().unwrap();
    }
    std::fs::remove_dir_all(dir).unwrap();
}

// -- Uploads in pieces -------------------------------------------------------

/// PUTs `body` as the piece `range` says; the answer's status, and where it
/// says the upload stands.
async fn put_range(
    server: &TestServer,
    ready: &pb::UploadReady,
    range: &str,
    body: Vec<u8>,
) -> (u16, Option<u64>) {
    let response = reqwest::Client::new()
        .put(media_url(server, &ready.blob))
        .bearer_auth(&ready.token)
        .header("content-range", range)
        .body(body)
        .send()
        .await
        .unwrap();
    let status = response.status().as_u16();
    let answer = response.bytes().await.unwrap();
    let at = serde_json::from_slice::<serde_json::Value>(&answer)
        .ok()
        .and_then(|answer| answer["at"].as_u64());
    (status, at)
}

/// PUTs bytes `from..to` of `sealed` as one piece.
async fn put_piece(
    server: &TestServer,
    ready: &pb::UploadReady,
    sealed: &[u8],
    from: usize,
    to: usize,
) -> (u16, Option<u64>) {
    let range = format!("bytes {from}-{}/{}", to - 1, sealed.len());
    put_range(server, ready, &range, sealed[from..to].to_vec()).await
}

/// Asks how far an upload of `size` bytes has come.
async fn stands(server: &TestServer, ready: &pb::UploadReady, size: usize) -> (u16, Option<u64>) {
    put_range(server, ready, &format!("bytes */{size}"), Vec::new()).await
}

/// A connection that has sent the first half of the piece `from..to`, once the
/// server has written some of it.
async fn half_a_piece(
    server: &TestServer,
    ready: &pb::UploadReady,
    sealed: &[u8],
    from: usize,
    to: usize,
) -> tokio::net::TcpStream {
    use tokio::io::AsyncWriteExt;
    let mut socket = tokio::net::TcpStream::connect(server.addr).await.unwrap();
    let head = format!(
        "PUT /v1/media/{} HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {}\r\nContent-Range: bytes {from}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        hex(&ready.blob),
        ready.token,
        to - 1,
        sealed.len(),
        to - from
    );
    socket.write_all(head.as_bytes()).await.unwrap();
    socket
        .write_all(&sealed[from..from + (to - from) / 2])
        .await
        .unwrap();
    socket.flush().await.unwrap();
    let part = server
        .app
        .config
        .media_dir
        .join(format!("{}.part", hex(&ready.blob)));
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
    while !std::fs::metadata(&part).is_ok_and(|m| m.len() > from as u64) {
        let now = tokio::time::Instant::now();
        assert!(now < deadline, "the piece never started");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    socket
}

/// Bytes of the small files sent in pieces here, and where their first ends.
const FIRST: usize = 65_536;

fn small_file() -> File {
    File::of(&(0..200_000u32).map(|i| (i % 253) as u8).collect::<Vec<_>>())
}

#[tokio::test]
async fn a_file_in_pieces_comes_back_byte_for_byte() {
    let (server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let plain: Vec<u8> = (0..40u32 << 20).map(|i| (i % 251) as u8).collect();
    let file = File::of(&plain);
    let size = file.sealed.len();
    let piece = moose_server::media::pieces::PIECE_BYTES as usize;
    let ready = client.create_upload(file.create(channel)).await.unwrap();
    for n in 0..2 {
        let (from, to) = (n * piece, (n + 1) * piece);
        assert_eq!(
            put_piece(&server, &ready, &file.sealed, from, to).await,
            (202, Some(to as u64))
        );
    }
    assert_eq!(
        put_piece(&server, &ready, &file.sealed, 2 * piece, size).await,
        (204, None)
    );
    // The answer to the last piece may be lost: asking says it is all there.
    assert_eq!(stands(&server, &ready, size).await, (204, None));

    client
        .send_files(channel, group.epoch(), vec![ready.blob.clone()])
        .await
        .unwrap();
    let (status, body, _) = fetch(&server, &ready.blob, &file.secret(), None).await;
    assert_eq!(status, 200);
    assert_eq!(Sha256::digest(&body), Sha256::digest(&file.sealed));
}

#[tokio::test]
async fn an_upload_cut_off_goes_on_where_it_stood() {
    let (server, owner, mut client) = founded().await;
    let (channel, ..) = channel_with_group(&owner, &mut client).await;
    let file = small_file();
    let size = file.sealed.len();
    let ready = client.create_upload(file.create(channel)).await.unwrap();
    assert_eq!(
        put_piece(&server, &ready, &file.sealed, 0, FIRST).await.0,
        202
    );
    // The connection drops with half of the second piece sent.
    drop(half_a_piece(&server, &ready, &file.sealed, FIRST, 2 * FIRST).await);
    assert_eq!(
        stands(&server, &ready, size).await,
        (202, Some(FIRST as u64))
    );
    assert_eq!(
        put_piece(&server, &ready, &file.sealed, FIRST, size)
            .await
            .0,
        204
    );
    let stored = server.app.config.media_dir.join(hex(&ready.blob));
    assert_eq!(std::fs::read(stored).unwrap(), file.sealed);
}

#[tokio::test]
async fn of_two_writers_one_counts() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (server, owner, mut client) = founded().await;
    let (channel, ..) = channel_with_group(&owner, &mut client).await;
    let file = small_file();
    let size = file.sealed.len();
    let ready = client.create_upload(file.create(channel)).await.unwrap();
    // One is half way through the piece when the other sends all of it.
    let mut slow = half_a_piece(&server, &ready, &file.sealed, 0, FIRST).await;
    assert_eq!(
        put_piece(&server, &ready, &file.sealed, 0, FIRST).await,
        (202, Some(FIRST as u64))
    );
    slow.write_all(&file.sealed[FIRST / 2..FIRST])
        .await
        .unwrap();
    let mut answer = String::new();
    slow.read_to_string(&mut answer).await.unwrap();
    assert_eq!(&answer[9..12], "409", "{answer}");
    assert!(answer.ends_with(&format!("{{\"at\":{FIRST}}}")), "{answer}");

    assert_eq!(
        put_piece(&server, &ready, &file.sealed, FIRST, size)
            .await
            .0,
        204
    );
    let stored = server.app.config.media_dir.join(hex(&ready.blob));
    assert_eq!(std::fs::read(stored).unwrap(), file.sealed);
}

#[tokio::test]
async fn a_piece_out_of_place_or_of_another_length_is_refused() {
    let (server, owner, mut client) = founded().await;
    let (channel, ..) = channel_with_group(&owner, &mut client).await;
    let file = small_file();
    let size = file.sealed.len();
    let ready = client.create_upload(file.create(channel)).await.unwrap();
    assert_eq!(
        put_piece(&server, &ready, &file.sealed, FIRST, size).await,
        (409, Some(0))
    );
    let first = format!("bytes 0-999/{size}");
    for (range, length, why) in [
        (
            format!("bytes 0-999/{}", size + 1),
            1000,
            "another size of file",
        ),
        (first.clone(), 999, "shorter than it says"),
        (first.clone(), 1001, "longer than it says"),
        (format!("bytes */{size}"), 1, "a question with a body"),
        (
            format!("bytes 0-{size}/{size}"),
            10,
            "past the end of the file",
        ),
        ("bytes 0-".into(), 1, "not a range"),
    ] {
        let body = vec![0; length];
        assert_eq!(
            put_range(&server, &ready, &range, body).await.0,
            400,
            "{why}"
        );
    }
    let wrong = pb::UploadReady {
        attach_secret: vec![],
        blob: ready.blob.clone(),
        token: "not-the-token".into(),
    };
    assert_eq!(stands(&server, &wrong, size).await.0, 401);
    // None of it counted.
    assert_eq!(stands(&server, &ready, size).await, (202, Some(0)));
    assert_eq!(
        put_piece(&server, &ready, &file.sealed, 0, FIRST).await.0,
        202
    );
    // Begun in pieces, it isn't taken whole any more.
    assert_eq!(put(&server, &ready, vec![0; 100]).await, 401);
    assert_eq!(
        put_piece(&server, &ready, &file.sealed, FIRST, size)
            .await
            .0,
        204
    );
    // Used up.
    assert_eq!(
        put_piece(&server, &ready, &file.sealed, 0, FIRST).await.0,
        401
    );
}

#[tokio::test]
async fn a_piece_over_16_mib_is_refused() {
    let (server, owner, mut client) = founded().await;
    let (channel, ..) = channel_with_group(&owner, &mut client).await;
    let piece = moose_server::media::pieces::PIECE_BYTES as usize;
    assert_eq!(piece, 16_777_216);
    let size = piece + 1000;
    let ready = client
        .create_upload(pb::CreateUpload {
            size: size as u64,
            ..File::of(b"x").create(channel)
        })
        .await
        .unwrap();
    let over = format!("bytes 0-{piece}/{size}");
    assert_eq!(
        put_range(&server, &ready, &over, vec![0; piece + 1])
            .await
            .0,
        400
    );
    let most = format!("bytes 0-{}/{size}", piece - 1);
    assert_eq!(
        put_range(&server, &ready, &most, vec![0; piece]).await,
        (202, Some(piece as u64))
    );
}

#[tokio::test]
async fn pieces_keep_the_token_alive_but_not_past_22_hours() {
    let (server, owner, mut client) = founded().await;
    let (channel, ..) = channel_with_group(&owner, &mut client).await;
    let file = small_file();
    let ready = client.create_upload(file.create(channel)).await.unwrap();
    let times = async |created: u64, expires: u64| {
        sqlx::query("UPDATE blobs SET created_at = $1, token_expires = $2 WHERE id = $3")
            .bind(created as i64)
            .bind(expires as i64)
            .bind(&ready.blob)
            .execute(&server.pool)
            .await
            .unwrap();
    };
    let expires = async || {
        sqlx::query_scalar::<_, i64>("SELECT token_expires FROM blobs WHERE id = $1")
            .bind(&ready.blob)
            .fetch_one(&server.pool)
            .await
            .unwrap() as u64
    };
    let before = now();
    times(before, before + 30).await;
    assert_eq!(
        put_piece(&server, &ready, &file.sealed, 0, FIRST).await.0,
        202
    );
    let later = expires().await;
    assert!((before + 3600..=now() + 3600).contains(&later), "{later}");

    // Ten minutes short of 22 hours after it started, that is all it gets.
    let created = now() - 22 * 3600 + 600;
    times(created, now() + 30).await;
    assert_eq!(
        put_piece(&server, &ready, &file.sealed, FIRST, 2 * FIRST)
            .await
            .0,
        202
    );
    assert_eq!(expires().await, created + 22 * 3600);
}

#[tokio::test]
async fn an_upload_left_half_done_is_swept_and_gives_its_room_back() {
    let (server, owner, mut client) = founded().await;
    let (channel, ..) = channel_with_group(&owner, &mut client).await;
    let before = media_bytes(&server).await;
    let file = small_file();
    let ready = client.create_upload(file.create(channel)).await.unwrap();
    assert_eq!(
        put_piece(&server, &ready, &file.sealed, 0, FIRST).await.0,
        202
    );
    let part = server
        .app
        .config
        .media_dir
        .join(format!("{}.part", hex(&ready.blob)));
    assert!(part.exists());
    sqlx::query("UPDATE blobs SET token_expires = 0 WHERE id = $1")
        .bind(&ready.blob)
        .execute(&server.pool)
        .await
        .unwrap();
    server.app.media.sweep(now()).await.unwrap();
    assert!(!part.exists());
    assert_eq!(media_bytes(&server).await, before);
    assert_eq!(stands(&server, &ready, file.sealed.len()).await.0, 401);
}

#[tokio::test]
async fn a_server_started_again_knows_how_far_an_upload_came() {
    let (server, owner, mut client) = founded().await;
    let (channel, ..) = channel_with_group(&owner, &mut client).await;
    let file = small_file();
    let size = file.sealed.len();
    let ready = client.create_upload(file.create(channel)).await.unwrap();
    assert_eq!(
        put_piece(&server, &ready, &file.sealed, 0, FIRST).await.0,
        202
    );
    drop(client);
    // The same files, which the harness gives a folder of its own each time.
    let folder = server.app.config.media_dir.clone();
    let server = server
        .restart_with(move |c| {
            for entry in std::fs::read_dir(&folder).unwrap() {
                let entry = entry.unwrap();
                std::fs::rename(entry.path(), c.media_dir.join(entry.file_name())).unwrap();
            }
        })
        .await;
    assert_eq!(
        stands(&server, &ready, size).await,
        (202, Some(FIRST as u64))
    );
    assert_eq!(
        put_piece(&server, &ready, &file.sealed, FIRST, size)
            .await
            .0,
        204
    );
    let stored = server.app.config.media_dir.join(hex(&ready.blob));
    assert_eq!(std::fs::read(stored).unwrap(), file.sealed);
}

// -- Libraries ---------------------------------------------------------------

/// An upload of `size` sealed bytes for `set`, which need not be sent.
fn declared(channel: u64, set: &[u8], size: u64) -> pb::CreateUpload {
    pb::CreateUpload {
        size,
        set: set.to_vec(),
        ..File::of(b"declared").create(channel)
    }
}

/// Publishes `file` as a version of a new item, and answers its message and
/// blob.
async fn published(
    server: &TestServer,
    client: &mut Client,
    (channel, epoch): (u64, u64),
    file: &File,
) -> (u64, Vec<u8>) {
    let root = item(client, channel, epoch).await;
    let set = open_set(client, channel, root, 0).await.unwrap().set;
    let create = pb::CreateUpload {
        set: set.clone(),
        ..file.create(channel)
    };
    let ready = client.create_upload(create).await.unwrap();
    assert_eq!(put(server, &ready, file.sealed.clone()).await, 204);
    let version = send(client, publishing(channel, epoch, root, &set))
        .await
        .unwrap();
    (version, ready.blob)
}

fn libraries_full(err: &pb::Error) {
    assert_eq!(
        (code(err), err.message.as_str()),
        (
            ErrorCode::Unavailable,
            "There is no room for more in the libraries here. Delete old versions, or ask this server's owner for more room."
        )
    );
}

#[tokio::test]
async fn a_library_takes_a_file_chat_refuses() {
    let (server, owner, mut client) = founded_with(|c| {
        per_channel(c);
        c.max_file_mb = 1;
        c.max_library_file_mb = 5;
    })
    .await;
    let (chat, ..) = channel_with_group(&owner, &mut client).await;
    let (downloads, epoch) = library(&owner, &mut client).await;
    let file = File::of(&vec![7; 3_000_000]);
    let err = client.create_upload(file.create(chat)).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::TooLarge);
    published(&server, &mut client, (downloads, epoch), &file).await;
    let set = new_set(&mut client, downloads, epoch).await;
    let over = attachment::sealed_len(attachment::padme(5_000_000)) + 1;
    let err = client
        .create_upload(declared(downloads, &set, over))
        .await
        .unwrap_err();
    assert_eq!(
        (code(&err), err.message.as_str()),
        (ErrorCode::TooLarge, "Files can be up to 5 MB here.")
    );
}

#[tokio::test]
async fn a_small_cap_lowers_the_library_limit_and_the_server_starts() {
    let (server, owner, mut client) = founded_with(|c| {
        per_channel(c);
        c.media_max_gb = 3;
    })
    .await;
    let (downloads, epoch) = library(&owner, &mut client).await;
    let set = new_set(&mut client, downloads, epoch).await;
    let (_, ready) = Client::login(&server, &owner).await;
    let most = ready.max_library_file;
    assert!((1_000_000_000..=1_500_000_000).contains(&most), "{most}");
    assert_eq!(ready.max_release_files, 100);
    let sealed = attachment::sealed_len(attachment::padme(most));
    let err = client
        .create_upload(declared(downloads, &set, sealed + 1))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::TooLarge);
    client
        .create_upload(declared(downloads, &set, sealed))
        .await
        .unwrap();
}

#[tokio::test]
async fn libraries_take_half_the_room_and_leave_chat_its_own() {
    let (_server, owner, mut client) = founded_with(|c| {
        per_channel(c);
        c.media_max_gb = 1;
    })
    .await;
    let (chat, ..) = channel_with_group(&owner, &mut client).await;
    let (downloads, epoch) = library(&owner, &mut client).await;
    let set = new_set(&mut client, downloads, epoch).await;
    client
        .create_upload(declared(downloads, &set, 300_000_000))
        .await
        .unwrap();
    // Past half of the cap.
    libraries_full(
        &client
            .create_upload(declared(downloads, &set, 300_000_000))
            .await
            .unwrap_err(),
    );
    // Chat takes what brings all files to 696 MB, and a library of 360 MB
    // would still be within its half, but not within three quarters of all.
    for _ in 0..4 {
        client
            .create_upload(declared(chat, &[], 99_000_000))
            .await
            .unwrap();
    }
    libraries_full(
        &client
            .create_upload(declared(downloads, &set, 60_000_000))
            .await
            .unwrap_err(),
    );
    client
        .create_upload(declared(chat, &[], 60_000_000))
        .await
        .unwrap();
}

#[tokio::test]
async fn deleting_a_version_makes_room_for_the_next() {
    let (server, owner, mut client) = founded_with(|c| {
        per_channel(c);
        c.media_max_gb = 1;
    })
    .await;
    let (downloads, epoch) = library(&owner, &mut client).await;
    let file = File::of(b"version one");
    let (message, blob) = published(&server, &mut client, (downloads, epoch), &file).await;
    let set = new_set(&mut client, downloads, epoch).await;
    // As if it were large, without sending that much.
    sqlx::query("UPDATE blobs SET size = 400000000 WHERE id = $1")
        .bind(&blob)
        .execute(&server.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE media_usage SET bytes = bytes + 400000000 - $1")
        .bind(file.sealed.len() as i64)
        .execute(&server.pool)
        .await
        .unwrap();
    libraries_full(
        &client
            .create_upload(declared(downloads, &set, 200_000_000))
            .await
            .unwrap_err(),
    );
    client
        .submit_change(
            &owner.identity,
            Change::DeleteMessage(pb::DeleteMessage {
                channel: downloads,
                message_id: message.to_be_bytes().to_vec(),
            }),
        )
        .await;
    let started = std::time::Instant::now();
    loop {
        server.app.media.sweep(now()).await.unwrap();
        if media_bytes(&server).await == 0 {
            break;
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "the version's file is still counted"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    client
        .create_upload(declared(downloads, &set, 200_000_000))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_sealed_upload_to_a_library_is_asked_to_sign_in() {
    let (server, owner, mut client) = founded_with(per_channel).await;
    let (downloads, epoch) = library(&owner, &mut client).await;
    let (answer, mut tokens) = fetch_tokens(
        &mut client,
        &[(Class::Upload, 0, 1), (Class::Send, downloads, 1)],
    )
    .await;
    let (upload, text) = (tokens.remove(0), tokens.remove(0));
    let file = File::of(b"a build");
    let create = Request::CreateUpload(pb::CreateUpload {
        payment: Some(payment(&answer, &upload)),
        ..file.create(downloads)
    });
    let err = sealed(&server, create).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::SendSignedIn);
    let text = Request::SendMessage(pb::SendMessage {
        channel: downloads,
        epoch,
        envelope: vec![1; 64],
        send_id: vec![1; 16],
        payment: Some(payment(&answer, &text)),
        ..Default::default()
    });
    let err = sealed(&server, text).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::SendSignedIn);
    published(&server, &mut client, (downloads, epoch), &file).await;
}

#[tokio::test]
async fn what_someone_published_stays_when_their_account_goes() {
    use moose_server::operator;
    let (server, owner, mut client) = founded_with(per_channel).await;
    make_home_account(&server, &owner, "owner").await;
    let (downloads, epoch) = library(&owner, &mut client).await;
    let file = File::of(b"a release");
    let (message, blob) = published(&server, &mut client, (downloads, epoch), &file).await;
    let domain = moose_core::address::Host::parse(DOMAIN).unwrap();
    operator::delete(&server.pool, &domain, "owner", true)
        .await
        .unwrap();
    server.app.media.sweep(now()).await.unwrap();
    let kept: i64 =
        sqlx::query_scalar("SELECT count(*) FROM messages WHERE id = $1 AND envelope <> ''")
            .bind(message as i64)
            .fetch_one(&server.pool)
            .await
            .unwrap();
    assert_eq!(kept, 1);
    assert_eq!(fetch(&server, &blob, &file.secret(), None).await.0, 200);
}

// -- Welcomes, trees and commits in parts -----------------------------------

/// A member joined by invite `code`, logged in.
async fn joined(
    server: &TestServer,
    owner: &Person,
    owner_client: &mut Client,
    code: &[u8],
) -> (Person, Client) {
    owner_client
        .submit_change(&owner.identity, invite(code))
        .await;
    let person = Person::new();
    let (mut client, _) = Client::login(server, &person).await;
    let entry = client.entry(&person.identity, join(&person, code)).await;
    client.submit(entry).await.unwrap();
    (person, client)
}

#[tokio::test]
async fn a_device_is_given_only_its_own_welcome_entries_and_the_tree() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, me, mut group, _) = channel_with_group(&owner, &mut owner_client).await;
    let (alice, mut alice_client) = joined(&server, &owner, &mut owner_client, b"alice").await;
    let (carol, mut carol_client) = joined(&server, &owner, &mut owner_client, b"carol").await;
    let (alice_device, carol_device) = (device(&alice), device(&carol));
    alice_client
        .publish_packages(vec![alice_device.key_package().unwrap()])
        .await
        .unwrap();
    carol_client
        .publish_packages(vec![carol_device.key_package().unwrap()])
        .await
        .unwrap();
    let packages = [&alice, &carol]
        .into_iter()
        .map(|p| (p.device.public(), p.device.public()))
        .collect::<Vec<_>>();
    let mut claimed = std::collections::BTreeMap::new();
    for (device_key, _) in packages {
        let package = owner_client.claim_package(&device_key).await.unwrap();
        claimed.insert(device_key, package);
    }
    let head = owner_client.head().await.sequence;
    let readers = readers_at(&owner_client.entries().await.unwrap(), channel, head);
    let sent = commit_to(
        &mut owner_client,
        &me,
        &mut group,
        channel,
        &readers,
        &claimed,
    )
    .await;
    assert!(!sent.tree.is_empty(), "the tree travels beside the welcome");

    let alice_welcome = alice_client.welcome(channel, 1).await.unwrap();
    let carol_welcome = carol_client.welcome(channel, 1).await.unwrap();
    assert_eq!(alice_welcome.tree, sent.tree);
    assert!(alice_welcome.welcome.len() < sent.welcome.len());
    assert_ne!(alice_welcome.welcome, carol_welcome.welcome);
    // Each joins by its own copy; Alice's copy opens nothing for Carol.
    let at = |_| Ok(readers.clone());
    let hint = moose_e2ee::encryption::commit_head_hint(&sent.commit);
    assert!(
        carol_device
            .join_at(&alice_welcome.welcome, &alice_welcome.tree, hint, at)
            .is_err()
    );
    let alice_group = alice_device
        .join_at(&alice_welcome.welcome, &alice_welcome.tree, hint, |_| {
            Ok(readers.clone())
        })
        .unwrap();
    assert_eq!(alice_group.epoch(), group.epoch());
    // A reader the welcome doesn't add finds none for it.
    let err = owner_client.welcome(channel, 1).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotFound);

    // A welcome stored before trees went beside it (no tree, no packages
    // recorded) goes whole to whoever may read, as before.
    sqlx::query("UPDATE group_commits SET tree = NULL WHERE channel = $1 AND epoch = 1")
        .bind(channel as i64)
        .execute(&server.app.pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM claimed_key_packages")
        .execute(&server.app.pool)
        .await
        .unwrap();
    let old = owner_client.welcome(channel, 1).await.unwrap();
    assert_eq!((old.welcome, old.tree), (sent.welcome, vec![]));
}

/// Splits an encoded commit into parts of `size` bytes, as an app does
/// with one too large for a frame.
fn parts(commit: &pb::SubmitCommit, size: usize) -> Vec<Request> {
    let whole = commit.encode_to_vec();
    let chunks: Vec<&[u8]> = whole.chunks(size).collect();
    chunks
        .iter()
        .enumerate()
        .map(|(index, bytes)| {
            Request::SubmitCommitPart(pb::SubmitCommitPart {
                index: index as u32,
                last: index + 1 == chunks.len(),
                bytes: bytes.to_vec(),
            })
        })
        .collect()
}

#[tokio::test]
async fn a_commit_sent_in_parts_is_ordered_whole_by_members_holding_a_place_briefly() {
    const PART: usize = 4096;
    let (server, owner, mut owner_client) = founded_with(|c| {
        // An upload in parts not finished within about a second lapses.
        c.large_reply_timeout = std::time::Duration::from_secs(1);
        c.slowest_link_bytes_per_second = u64::MAX;
        c.commit_part_bytes = PART;
    })
    .await;
    let (channel, me, mut group, head) = channel_with_group(&owner, &mut owner_client).await;
    let readers = readers_at(&owner_client.entries().await.unwrap(), channel, head);
    let commit = pb::SubmitCommit {
        unreadable_at: None,
        group: 0,
        channel,
        epoch: 1,
        commit: spare_commit(&me, &mut group, &readers),
        welcome: vec![],
        head_sequence: head,
        // Padding so the commit takes a few parts: few frames, as the
        // connection's request allowance counts each.
        tree: vec![7; 4 * PART],
    };
    let pieces = parts(&commit, PART);
    assert!((5..=8).contains(&pieces.len()), "{} parts", pieces.len());
    let last = pieces.len() - 1;
    let is_ok = |r: Result<Reply, pb::Error>| matches!(r, Ok(Reply::Ok(_)));

    // Out of order: a second part first is refused, and so is the last
    // once the parts before it went missing, and a part skipped.
    let err = owner_client.request(pieces[1].clone()).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::Malformed);
    let err = owner_client
        .request(pieces[last].clone())
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::Malformed);
    assert!(is_ok(owner_client.request(pieces[0].clone()).await));
    let err = owner_client.request(pieces[2].clone()).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::Malformed);
    // A part short of full size, other than the last, is refused.
    let short = parts(&commit, PART - 1);
    let err = owner_client.request(short[0].clone()).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::Malformed);

    // Someone who is no member holds no place.
    let stranger = Person::new();
    let (mut stranger_client, _) = Client::login(&server, &stranger).await;
    let err = stranger_client
        .request(pieces[0].clone())
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotAMember);

    // One place per member: a second connection of the same member waits.
    let mut holders = Vec::new();
    let mut members = Vec::new();
    for n in 0..4u8 {
        let (person, c) = joined(&server, &owner, &mut owner_client, &[b'm', n]).await;
        holders.push(c);
        members.push(person);
    }
    let (mut again, _) = Client::login(&server, &members[0]).await;
    let started = tokio::time::Instant::now();
    for (n, c) in holders.iter_mut().enumerate() {
        assert!(is_ok(c.request(pieces[0].clone()).await), "member {n}");
    }
    let err = again.request(pieces[0].clone()).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::RateLimited);
    // Four places taken: a fifth member is told to wait, to its last part.
    for (n, piece) in pieces.iter().enumerate() {
        let err = owner_client.request(piece.clone()).await.unwrap_err();
        assert_eq!(code(&err), ErrorCode::RateLimited, "part {n}");
    }
    // Members that keep sending parts, but too slowly to finish within the
    // whole upload's time, lose their places though their connections stay
    // open: sending a part doesn't extend it.
    for (step, piece) in pieces[1..4].iter().enumerate() {
        tokio::time::sleep_until(
            started + std::time::Duration::from_millis(500 * (step as u64 + 1)),
        )
        .await;
        for (n, c) in holders.iter_mut().enumerate() {
            let reply = c.request(piece.clone()).await;
            if started.elapsed() < std::time::Duration::from_millis(900) {
                assert!(is_ok(reply), "member {n} part {}", step + 1);
            }
        }
    }
    tokio::time::sleep_until(started + std::time::Duration::from_millis(1_700)).await;
    assert!(is_ok(owner_client.request(pieces[0].clone()).await));
    for piece in &pieces[1..last] {
        assert!(is_ok(owner_client.request(piece.clone()).await));
    }
    match owner_client.request(pieces[last].clone()).await {
        Ok(Reply::CommitAccepted(a)) => assert_eq!(a.epoch, 2),
        other => panic!("unexpected reply {other:?}"),
    }
    assert_eq!(owner_client.commits(channel, 0).await.unwrap().epoch, 2);
    drop(holders);
}

#[tokio::test]
async fn a_commit_or_a_welcome_with_its_tree_too_large_for_one_reply_is_refused() {
    let (_server, owner, mut owner_client) = founded().await;
    let (channel, me, mut group, head) = channel_with_group(&owner, &mut owner_client).await;
    let readers = readers_at(&owner_client.entries().await.unwrap(), channel, head);
    let commit = spare_commit(&me, &mut group, &readers);
    let limit = moose_server::delivery::MAX_REPLY_PART_BYTES;
    // Under 32 MiB in all, but the welcome and the tree together would
    // make a reply past the frame.
    let submit = pb::SubmitCommit {
        unreadable_at: None,
        group: 0,
        channel,
        epoch: 1,
        commit,
        welcome: vec![1; limit / 2 + 1],
        head_sequence: head,
        tree: vec![2; limit / 2 + 1],
    };
    for piece in parts(&submit, moose_proto::COMMIT_PART_BYTES)
        .iter()
        .rev()
        .skip(1)
        .rev()
    {
        assert!(matches!(
            owner_client.request(piece.clone()).await,
            Ok(Reply::Ok(_))
        ));
    }
    let last = parts(&submit, moose_proto::COMMIT_PART_BYTES)
        .pop()
        .unwrap();
    let err = owner_client.request(last).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::TooLarge);
}

/// `cargo test -p moose-server --release --test delivery creating_a_group_of_3000 -- --ignored --nocapture`
#[tokio::test]
#[ignore = "takes minutes: run it by hand, in release, when commit parts or the limits on their size change"]
async fn creating_a_group_of_3000_devices_passes_through_the_server_in_parts() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, me, mut group, head) = channel_with_group(&owner, &mut owner_client).await;
    let (bob, mut bob_client) = joined(&server, &owner, &mut owner_client, b"bob").await;
    let bob_device = device(&bob);
    bob_client
        .publish_packages(vec![bob_device.key_package().unwrap()])
        .await
        .unwrap();
    let bob_package = owner_client
        .claim_package(&bob.device.public())
        .await
        .unwrap();
    // Bob and 2,998 devices of strangers: the server checks no welcome's
    // members, only its size and who asks.
    let mut readers = readers_at(&owner_client.entries().await.unwrap(), channel, head);
    let strangers: Vec<(Person, Device)> = (0..2_998)
        .map(|_| {
            let p = Person::new();
            let d = device(&p);
            (p, d)
        })
        .collect();
    let mut packages = std::collections::BTreeMap::new();
    packages.insert(bob.device.public(), bob_package);
    for (p, d) in &strangers {
        readers
            .devices
            .insert(p.device.public(), p.identity.public());
        packages.insert(p.device.public(), d.key_package().unwrap());
    }
    readers
        .devices
        .insert(bob.device.public(), bob.identity.public());
    let started = std::time::Instant::now();
    let commit = me
        .reconcile(&mut group, &readers, &|d| packages.get(d).cloned(), false)
        .unwrap()
        .unwrap();
    let create_ms = started.elapsed().as_millis();
    let submit = pb::SubmitCommit {
        unreadable_at: None,
        group: 0,
        channel,
        epoch: group.epoch(),
        commit: commit.commit,
        welcome: commit.welcome.unwrap(),
        head_sequence: head,
        tree: commit.tree.unwrap(),
    };
    let size = submit.commit.len() + submit.welcome.len() + submit.tree.len();
    println!("create_ms {create_ms} bytes {size}");
    // Over the 15 MiB an app sends whole, and the old commit limit.
    assert!(size > 15 * 1024 * 1024, "{size}");
    let pieces = parts(&submit, moose_proto::COMMIT_PART_BYTES);
    for piece in &pieces[..pieces.len() - 1] {
        assert!(matches!(
            owner_client.request(piece.clone()).await,
            Ok(Reply::Ok(_))
        ));
    }
    match owner_client.request(pieces[pieces.len() - 1].clone()).await {
        Ok(Reply::CommitAccepted(a)) => assert_eq!(a.epoch, submit.epoch + 1),
        other => panic!("unexpected reply {other:?}"),
    }
    group.merge_own_commit(&me).unwrap();
    let w = bob_client.welcome(channel, submit.epoch).await.unwrap();
    println!(
        "welcome bytes {} tree bytes {}",
        w.welcome.len(),
        w.tree.len()
    );
    assert!(w.welcome.len() < 64 * 1024, "only Bob's entry");
    let bob_group = bob_device
        .join(&w.welcome, &w.tree, |_| Ok(readers.clone()))
        .unwrap();
    assert_eq!(bob_group.epoch(), group.epoch());
}

// -- Groups shared by readers ----------------------------------------------

async fn segments(client: &mut Client, channel: u64) -> Vec<(u64, u64, u64, u64)> {
    match client
        .request(Request::GetSegments(pb::GetSegments { channel, group: 0 }))
        .await
        .unwrap()
    {
        Reply::Segments(s) => s
            .segments
            .iter()
            .map(|s| (s.channel_start, s.group, s.group_start, s.ended_at_head))
            .collect(),
        other => panic!("unexpected reply {other:?}"),
    }
}

async fn claim(client: &mut Client, group: u64, head: u64) -> Result<u64, pb::Error> {
    client
        .request(Request::ClaimCommit(pb::ClaimCommit {
            group,
            head_sequence: head,
            restart_at: 0,
        }))
        .await
        .map(|r| match r {
            Reply::CommitLease(l) => l.expires_at,
            other => panic!("unexpected reply {other:?}"),
        })
}

async fn claim_restart(
    client: &mut Client,
    group: u64,
    head: u64,
    at: u64,
) -> Result<pb::CommitLease, pb::Error> {
    let claim = pb::ClaimCommit {
        group,
        head_sequence: head,
        restart_at: at,
    };
    let reply = client.request(Request::ClaimCommit(claim)).await;
    reply.map(|r| match r {
        Reply::CommitLease(l) => l,
        other => panic!("unexpected reply {other:?}"),
    })
}

fn text_channel(name: &str) -> Change {
    Change::CreateChannel(pb::CreateChannel {
        kind: pb::ChannelKind::Text as i32,
        name: name.into(),
        ..Default::default()
    })
}

fn hide(channel: u64) -> Change {
    Change::SetOverwrite(pb::SetOverwrite {
        target: Some(pb::set_overwrite::Target::Channel(channel)),
        subject: Some(pb::set_overwrite::Subject::Role(
            moose_core::community::EVERYONE,
        )),
        allow: 0,
        deny: moose_core::permissions::Permissions::VIEW_CHANNEL.0,
    })
}

fn show(channel: u64) -> Change {
    Change::SetOverwrite(pb::SetOverwrite {
        target: Some(pb::set_overwrite::Target::Channel(channel)),
        subject: Some(pb::set_overwrite::Subject::Role(
            moose_core::community::EVERYONE,
        )),
        allow: 0,
        deny: 0,
    })
}

/// A commit starting `group_name`'s MLS group at its first epoch, for the
/// readers of `channel` at the log's head, sent naming the group.
async fn start_shared_group(
    owner: &Person,
    client: &mut Client,
    group_name: u64,
    channel: u64,
    packages: &std::collections::BTreeMap<PublicKey, Vec<u8>>,
) -> (Device, Group, u64) {
    let me = device(owner);
    let entries = client.entries().await.unwrap();
    let head = entries.len() as u64 - 1;
    let readers = readers_at(&entries, channel, head);
    let mut group = me.create_group(group_name, 0, readers.head).unwrap();
    let mut moved = readers.clone();
    moved.head.sequence = head;
    let commit = me
        .reconcile(&mut group, &moved, &|d| packages.get(d).cloned(), true)
        .unwrap()
        .expect("a first commit");
    let submit = pb::SubmitCommit {
        unreadable_at: None,
        group: group_name,
        channel,
        epoch: 0,
        commit: commit.commit,
        welcome: commit.welcome.unwrap_or_default(),
        head_sequence: head,
        tree: commit.tree.unwrap_or_default(),
    };
    assert_eq!(client.commit(submit).await.unwrap(), 1);
    group.merge_own_commit(&me).unwrap();
    (me, group, head)
}

#[tokio::test]
async fn a_moved_channel_waits_for_its_new_groups_commit_which_starts_its_next_segment() {
    let (server, owner, mut client) = founded_with(|c| {
        c.group_mode = moose_core::encryption::GroupMode::Shared;
    })
    .await;
    let general = client
        .submit_change(&owner.identity, text_channel("general"))
        .await;
    let random = client
        .submit_change(&owner.identity, text_channel("random"))
        .await;
    let (bob, _bob_client) = joined(&server, &owner, &mut client, b"bob").await;
    let packages = [(bob.device.public(), device(&bob).key_package().unwrap())].into();
    // Both open to everyone: one group, named by general, carries both.
    let (me, mut group, _) =
        start_shared_group(&owner, &mut client, general, general, &packages).await;
    assert_eq!(
        segments(&mut client, random).await,
        vec![(1, general, 1, 0)]
    );
    client.send(random, 1, b"sealed".to_vec()).await.unwrap();
    let groups = match client
        .request(Request::GetGroups(pb::GetGroups { at: 0 }))
        .await
        .unwrap()
    {
        Reply::Groups(g) => g.groups,
        other => panic!("unexpected reply {other:?}"),
    };
    assert_eq!(groups.len(), 1);
    assert_eq!(
        (groups[0].group, groups[0].channels.clone()),
        (general, vec![general, random])
    );

    // Hiding random moves it to a group of its own: until that group's
    // first commit, a message there is behind, at any epoch.
    let moved = client.submit_change(&owner.identity, hide(random)).await;
    // general's group no longer carries random, whose segment there runs
    // on until its new group's first commit.
    assert_eq!(
        group_segments(&mut client, general).await,
        vec![(general, 1, general, 1)]
    );
    let behind = client
        .send(random, 1, b"sealed".to_vec())
        .await
        .unwrap_err();
    assert_eq!(code(&behind), ErrorCode::GroupBehind);
    client.send(general, 1, b"sealed".to_vec()).await.unwrap();
    // general's group moves on to epoch 2 meanwhile: random's last epoch
    // there.
    let entries = client.entries().await.unwrap();
    let readers = readers_at(&entries, general, moved);
    let commit = spare_commit(&me, &mut group, &readers);
    let submit = pb::SubmitCommit {
        unreadable_at: None,
        group: general,
        channel: general,
        epoch: 1,
        commit,
        welcome: vec![],
        head_sequence: moved,
        tree: vec![],
    };
    assert_eq!(client.commit(submit).await.unwrap(), 2);

    // The commit that starts it starts random's next segment, one channel
    // epoch past its last in general's group; the old one ends at the move.
    start_shared_group(&owner, &mut client, random, random, &Default::default()).await;
    assert_eq!(
        segments(&mut client, random).await,
        vec![(1, general, 1, moved), (3, random, 1, 0)]
    );
    let stale = client
        .send(random, 2, b"sealed".to_vec())
        .await
        .unwrap_err();
    assert_eq!(code(&stale), ErrorCode::StaleEpoch);
    client.send(random, 3, b"sealed".to_vec()).await.unwrap();
    client.send(general, 2, b"sealed".to_vec()).await.unwrap();
    // general's group stands as it was.
    assert_eq!(
        segments(&mut client, general).await,
        vec![(1, general, 1, 0)]
    );
    // Each group's current segments, by group.
    assert_eq!(
        group_segments(&mut client, random).await,
        vec![(random, 3, random, 1)]
    );
    assert_eq!(
        group_segments(&mut client, general).await,
        vec![(general, 1, general, 1)]
    );
    // The groups as they stood after any entry, for a device starting
    // there; none past the head.
    assert_eq!(
        groups_at(&mut client, moved - 1).await.unwrap(),
        vec![(general, vec![general, random])]
    );
    assert_eq!(
        groups_at(&mut client, moved).await.unwrap(),
        vec![(general, vec![general]), (random, vec![random])]
    );
    let head = client.head().await.sequence;
    assert_eq!(
        code(&groups_at(&mut client, head + 1).await.unwrap_err()),
        ErrorCode::Malformed
    );
    // A shared server says so on sign-in.
    let (_, ready) = Client::login(&server, &owner).await;
    assert!(ready.shared_groups);
}

async fn group_segments(client: &mut Client, group: u64) -> Vec<(u64, u64, u64, u64)> {
    match client
        .request(Request::GetSegments(pb::GetSegments { channel: 0, group }))
        .await
        .unwrap()
    {
        Reply::Segments(s) => s
            .segments
            .iter()
            .map(|s| (s.channel, s.channel_start, s.group, s.group_start))
            .collect(),
        other => panic!("unexpected reply {other:?}"),
    }
}

async fn groups_at(client: &mut Client, at: u64) -> Result<Vec<(u64, Vec<u64>)>, pb::Error> {
    client
        .request(Request::GetGroups(pb::GetGroups { at }))
        .await
        .map(|r| match r {
            Reply::Groups(g) => g
                .groups
                .into_iter()
                .map(|g| (g.group, g.channels))
                .collect(),
            other => panic!("unexpected reply {other:?}"),
        })
}

#[tokio::test]
async fn a_group_whose_named_channel_is_deleted_still_orders_its_other_channel_after_the_sweep() {
    let (server, owner, mut client) = founded_with(|c| {
        c.group_mode = moose_core::encryption::GroupMode::Shared;
    })
    .await;
    let general = client
        .submit_change(&owner.identity, text_channel("general"))
        .await;
    let random = client
        .submit_change(&owner.identity, text_channel("random"))
        .await;
    let (me, mut group, _) =
        start_shared_group(&owner, &mut client, general, general, &Default::default()).await;
    client
        .submit_change(
            &owner.identity,
            Change::DeleteChannel(pb::DeleteChannel { channel: general }),
        )
        .await;
    server
        .app
        .delivery
        .expire(&server.app.community)
        .await
        .unwrap();
    client.send(random, 1, b"sealed".to_vec()).await.unwrap();
    // A commit to the group, sent from random, still names general's group.
    let entries = client.entries().await.unwrap();
    let readers = readers_at(&entries, random, entries.len() as u64 - 1);
    let commit = spare_commit(&me, &mut group, &readers);
    let accepted = client
        .commit(pb::SubmitCommit {
            unreadable_at: None,
            group: 0,
            channel: random,
            epoch: 1,
            commit,
            welcome: vec![],
            head_sequence: readers.head.sequence,
            tree: vec![],
        })
        .await
        .unwrap();
    assert_eq!(accepted, 2);
    client.send(random, 2, b"sealed".to_vec()).await.unwrap();
    let page = client.commits(random, 0).await.unwrap();
    assert_eq!((page.epoch, page.commits.len()), (2, 2));
    assert!(page.commits.iter().all(|c| c.group == general));
}

#[tokio::test]
async fn a_group_formed_again_under_an_old_name_starts_where_the_old_one_stopped() {
    let (server, owner, mut client) = founded_with(|c| {
        c.group_mode = moose_core::encryption::GroupMode::Shared;
    })
    .await;
    let general = client
        .submit_change(&owner.identity, text_channel("general"))
        .await;
    let random = client
        .submit_change(&owner.identity, text_channel("random"))
        .await;
    // Bob reads general but, once it is hidden, not random.
    let (bob, _bob_client) = joined(&server, &owner, &mut client, b"bob").await;
    let packages = [(bob.device.public(), device(&bob).key_package().unwrap())].into();
    let (me, mut group, _) =
        start_shared_group(&owner, &mut client, general, general, &packages).await;
    // Hidden, random gets a group of its own, named by it.
    client.submit_change(&owner.identity, hide(random)).await;
    start_shared_group(&owner, &mut client, random, random, &Default::default()).await;
    // Shown again, it merges back into general's group, and its own
    // group is gone once general's group carries it.
    let shown = client.submit_change(&owner.identity, show(random)).await;
    let entries = client.entries().await.unwrap();
    let readers = readers_at(&entries, general, shown);
    let commit = spare_commit(&me, &mut group, &readers);
    let merged = pb::SubmitCommit {
        unreadable_at: None,
        group: general,
        channel: general,
        epoch: 1,
        commit,
        welcome: vec![],
        head_sequence: shown,
        tree: vec![],
    };
    assert_eq!(client.commit(merged).await.unwrap(), 2);
    server
        .app
        .delivery
        .expire(&server.app.community)
        .await
        .unwrap();
    let kept: Vec<(i64, i64)> =
        sqlx::query_as("SELECT channel, epoch FROM groups WHERE channel = $1")
            .bind(random as i64)
            .fetch_all(&server.app.pool)
            .await
            .unwrap();
    assert_eq!(kept, vec![(random as i64, 1)]);
    let commits: i64 = sqlx::query_scalar("SELECT count(*) FROM group_commits WHERE channel = $1")
        .bind(random as i64)
        .fetch_one(&server.app.pool)
        .await
        .unwrap();
    assert_eq!(commits, 0);

    // Hidden again, random's group takes its old name, so it starts at
    // the epoch the old group reached: never again at MLS group id
    // (random, 0).
    let hidden = client.submit_change(&owner.identity, hide(random)).await;
    let entries = client.entries().await.unwrap();
    let readers = readers_at(&entries, random, hidden);
    let first = |start: u64| {
        let mut group = me.create_group(random, start, readers.head).unwrap();
        let mut moved = readers.clone();
        moved.head.sequence = hidden;
        let commit = me
            .reconcile(&mut group, &moved, &|_| None, true)
            .unwrap()
            .unwrap();
        pb::SubmitCommit {
            unreadable_at: None,
            group: random,
            channel: random,
            epoch: start,
            commit: commit.commit,
            welcome: vec![],
            head_sequence: hidden,
            tree: commit.tree.unwrap_or_default(),
        }
    };
    let err = client.commit(first(0)).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::StaleEpoch);
    assert_eq!(client.commit(first(1)).await.unwrap(), 2);
}

#[tokio::test]
async fn a_replaced_groups_segment_ends_at_the_replacing_commits_head() {
    let (_server, owner, mut client) = founded_per_channel().await;
    let (channel, me, old, _) = channel_with_group(&owner, &mut client).await;
    // A message after a later entry, in the group about to be replaced.
    let later = client
        .submit_change(&owner.identity, text_channel("other"))
        .await;
    let at = old.epoch();
    client.send(channel, at, b"sealed".to_vec()).await.unwrap();
    let entries = client.entries().await.unwrap();
    let readers = readers_at(&entries, channel, later);
    let mut group = me.create_group(channel, at, readers.head).unwrap();
    let commit = me
        .reconcile(&mut group, &readers, &|_| None, true)
        .unwrap()
        .unwrap();
    let replacing = pb::SubmitCommit {
        unreadable_at: None,
        group: 0,
        channel,
        epoch: at,
        commit: commit.commit,
        welcome: vec![],
        head_sequence: later,
        tree: commit.tree.unwrap_or_default(),
    };
    assert_eq!(client.commit(replacing).await.unwrap(), at + 1);
    assert_eq!(
        segments(&mut client, channel).await,
        vec![(1, channel, 1, later), (at + 1, channel, at + 1, 0)]
    );
}

#[tokio::test]
async fn one_device_claims_the_start_of_a_group_whose_head_is_committed() {
    let (server, owner, mut owner_client) = founded_per_channel().await;
    let (channel, me, mut group, head) = channel_with_group(&owner, &mut owner_client).await;
    let (_bob, mut bob_client) = joined(&server, &owner, &mut owner_client, b"bob").await;
    let head_now = owner_client.head().await.sequence;
    let readers = readers_at(&owner_client.entries().await.unwrap(), channel, head);
    let commit = pb::SubmitCommit {
        channel,
        epoch: 1,
        commit: spare_commit(&me, &mut group, &readers),
        head_sequence: head_now,
        ..Default::default()
    };
    owner_client.commit(commit).await.unwrap();
    let err = claim(&mut bob_client, channel, head_now).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::AlreadyDone);

    let err = claim_restart(&mut bob_client, channel, head_now, 1)
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::StaleEpoch);
    let bobs = claim_restart(&mut bob_client, channel, head_now, 2)
        .await
        .unwrap();
    assert!(!bobs.other);
    let seen = claim_restart(&mut owner_client, channel, head_now, 2)
        .await
        .unwrap();
    assert!(seen.other);
    assert_eq!(seen.expires_at, bobs.expires_at);
}

#[tokio::test]
async fn one_device_claims_a_change_until_it_commits_or_its_claim_lapses() {
    let (server, owner, mut owner_client) = founded_per_channel().await;
    let (channel, me, mut group, head) = channel_with_group(&owner, &mut owner_client).await;
    let (bob, mut bob_client) = joined(&server, &owner, &mut owner_client, b"bob").await;
    let head_now = owner_client.head().await.sequence;
    // Only the change the group needs now can be claimed.
    let err = claim(&mut owner_client, channel, head_now - 1)
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::StaleHead);
    assert!(claim(&mut owner_client, channel, head_now).await.is_ok());
    // Asked again by its holder, it is the same lease, never stretched;
    // by anyone else, refused.
    sqlx::query("UPDATE commit_leases SET expires_at = expires_at - 30")
        .execute(&server.app.pool)
        .await
        .unwrap();
    let held: i64 = sqlx::query_scalar("SELECT expires_at FROM commit_leases")
        .fetch_one(&server.app.pool)
        .await
        .unwrap();
    assert_eq!(
        claim(&mut owner_client, channel, head_now).await.unwrap(),
        held as u64
    );
    let err = claim(&mut bob_client, channel, head_now).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::AlreadyDone);
    // The holder's commit ends it, and the change it made needs no one.
    let readers = readers_at(&owner_client.entries().await.unwrap(), channel, head);
    let commit = spare_commit(&me, &mut group, &readers);
    owner_client
        .commit(pb::SubmitCommit {
            unreadable_at: None,
            group: 0,
            channel,
            epoch: 1,
            commit,
            welcome: vec![],
            head_sequence: head_now,
            tree: vec![],
        })
        .await
        .unwrap();
    let leases: i64 = sqlx::query_scalar("SELECT count(*) FROM commit_leases")
        .fetch_one(&server.app.pool)
        .await
        .unwrap();
    assert_eq!(leases, 0);
    let err = claim(&mut bob_client, channel, head_now).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::AlreadyDone);

    // Carol joins: the next change.
    let (_carol, _carol_client) = joined(&server, &owner, &mut owner_client, b"carol").await;
    let head_now = owner_client.head().await.sequence;
    assert!(claim(&mut bob_client, channel, head_now).await.is_ok());
    let err = claim(&mut owner_client, channel, head_now)
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::AlreadyDone);
    // A refusal of the holder's commit ends it too: with no one else asking,
    // the holder may take it again one lease later, not at once, and anyone
    // else may meanwhile.
    let refusal = pb::SubmitCommit {
        channel,
        epoch: 2,
        commit: b"not a commit".to_vec(),
        head_sequence: head_now,
        ..Default::default()
    };
    let refused = bob_client.commit(refusal.clone()).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::Malformed);
    let err = claim(&mut bob_client, channel, head_now).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::AlreadyDone);
    sqlx::query("UPDATE commit_leases SET expires_at = expires_at - 60")
        .execute(&server.app.pool)
        .await
        .unwrap();
    assert!(claim(&mut bob_client, channel, head_now).await.is_ok());
    bob_client.commit(refusal).await.unwrap_err();
    assert!(claim(&mut owner_client, channel, head_now).await.is_ok());
    // A lapsed claim is anyone's but its holder's, who waits one more
    // lease while others take their turn.
    let lapse = |ago: i64| {
        sqlx::query("UPDATE commit_leases SET expires_at = extract(epoch from now())::bigint - $1")
            .bind(ago)
            .execute(&server.app.pool)
    };
    lapse(1).await.unwrap();
    let err = claim(&mut owner_client, channel, head_now)
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::AlreadyDone);
    assert!(claim(&mut bob_client, channel, head_now).await.is_ok());
    lapse(61).await.unwrap();
    assert!(claim(&mut bob_client, channel, head_now).await.is_ok());
    // Someone who can't read the group can't claim it.
    let hidden = owner_client
        .submit_change(&owner.identity, text_channel("staff"))
        .await;
    owner_client
        .submit_change(&owner.identity, hide(hidden))
        .await;
    let err = claim(&mut bob_client, hidden, head_now).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    // Nor read its segments; and this server keeps one group per channel.
    let err = bob_client
        .request(Request::GetSegments(pb::GetSegments {
            channel: 0,
            group: hidden,
        }))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    assert_eq!(group_segments(&mut owner_client, hidden).await, vec![]);
    let (_, ready) = Client::login(&server, &owner).await;
    assert!(!ready.shared_groups);
    drop(bob);
}

#[tokio::test]
async fn a_change_is_ranked_among_connected_readers_before_and_after_who_may_send() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, _me, _group, _head) = channel_with_group(&owner, &mut owner_client).await;
    let (bob, mut bob_client) = joined(&server, &owner, &mut owner_client, b"bob").await;
    let (carol, mut carol_client) = joined(&server, &owner, &mut owner_client, b"carol").await;
    // Carol may read but not send there.
    owner_client
        .submit_change(
            &owner.identity,
            Change::SetOverwrite(pb::SetOverwrite {
                target: Some(pb::set_overwrite::Target::Channel(channel)),
                subject: Some(pb::set_overwrite::Subject::Member(carol.id().to_vec())),
                allow: 0,
                deny: moose_core::permissions::Permissions::SEND_MESSAGES.0,
            }),
        )
        .await;
    let (frank, _frank_client) = joined(&server, &owner, &mut owner_client, b"frank").await;
    // Dave joins: the change to the channel's readers is ranked among the
    // devices connected here that read it before and after and may send:
    // never Dave, never Carol.
    let (dave, mut dave_client) = joined(&server, &owner, &mut owner_client, b"dave").await;
    let head = owner_client.head().await.sequence;
    let ranked = owner_client
        .event_where(|e| match e {
            pb::event::Event::GroupBehind(g) if g.head_sequence == head => Some(g),
            _ => None,
        })
        .await;
    assert_eq!((ranked.group, ranked.channel), (channel, channel));
    // Only the owner is in the group: no commit has added the others yet,
    // so they come after whoever can make one.
    let ranks = |head, waiting: [&Person; 2]| {
        let mut waiting = waiting.map(|p| p.device.public());
        waiting.sort_by_key(|d| moose_core::encryption::committer_order(channel, head, d));
        [&[owner.device.public()][..], &waiting]
            .concat()
            .iter()
            .map(|d| d.to_vec())
            .collect::<Vec<_>>()
    };
    let expected = ranks(head, [&bob, &frank]);
    assert_eq!(ranked.ranked, expected);
    // Every reader is told the same order, the joiner too.
    for c in [&mut bob_client, &mut carol_client, &mut dave_client] {
        let told = c
            .event_where(|e| match e {
                pb::event::Event::GroupBehind(g) if g.head_sequence == head => Some(g),
                _ => None,
            })
            .await;
        assert_eq!(told.ranked, expected);
    }
    // A reader not connected here isn't ranked.
    drop(bob_client);
    let gone = std::time::Instant::now();
    while server.app.events.is_connected(0, &bob.device.public()) {
        assert!(gone.elapsed() < std::time::Duration::from_secs(5));
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    owner_client
        .submit_change(&owner.identity, invite(b"erin"))
        .await;
    let erin = Person::new();
    let (mut erin_client, _) = Client::login(&server, &erin).await;
    let entry = erin_client
        .entry(&erin.identity, join(&erin, b"erin"))
        .await;
    let head = erin_client.submit(entry).await.unwrap().sequence;
    let ranked = owner_client
        .event_where(|e| match e {
            pb::event::Event::GroupBehind(g) if g.head_sequence == head => Some(g),
            _ => None,
        })
        .await;
    assert_eq!(ranked.ranked, ranks(head, [&dave, &frank]));
}

/// Naming a device would tell that its member is there.
#[tokio::test]
async fn no_device_of_someone_who_appears_offline_is_ranked() {
    let (server, owner, mut owner_client) = founded().await;
    channel_with_group(&owner, &mut owner_client).await;
    let (bob, mut bob_client) = joined(&server, &owner, &mut owner_client, b"bob").await;
    let ranked = async |client: &mut Client, code: &[u8]| {
        joined(&server, &owner, client, code).await;
        let head = client.head().await.sequence;
        let ranked = client.event_where(|e| match e {
            pb::event::Event::GroupBehind(g) if g.head_sequence == head => Some(g.ranked),
            _ => None,
        });
        ranked.await
    };
    let bobs = bob.device.public().to_vec();
    assert!(ranked(&mut owner_client, b"carol").await.contains(&bobs));
    for (hidden, code) in [(true, b"dave"), (false, b"erin")] {
        let hide = Request::SetStatus(pb::SetStatus {
            hidden: Some(hidden),
            ..Default::default()
        });
        bob_client.request(hide).await.unwrap();
        let named = ranked(&mut owner_client, code).await.contains(&bobs);
        assert_eq!(named, !hidden);
    }
    // Nor one of whom nobody was told yet.
    drop(bob_client);
    let gone = std::time::Instant::now();
    while server.app.events.is_connected(0, &bob.device.public()) {
        assert!(gone.elapsed() < std::time::Duration::from_secs(5));
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let _bob = Client::login_saying(&server, &bob, pb::Hidden::Yes).await;
    assert!(!ranked(&mut owner_client, b"frank").await.contains(&bobs));
}

/// The devices of `inside`, then those of `waiting`, each in the order that
/// shares the work out at log sequence `head`, as the server names them.
fn ranks(channel: u64, head: u64, inside: &[PublicKey], waiting: &[PublicKey]) -> Vec<Vec<u8>> {
    let sorted = |devices: &[PublicKey]| {
        let mut devices = devices.to_vec();
        devices.sort_by_key(|d| moose_core::encryption::committer_order(channel, head, d));
        devices
    };
    let ranked = [sorted(inside), sorted(waiting)].concat();
    ranked.iter().take(8).map(|d| d.to_vec()).collect()
}

#[tokio::test]
async fn a_change_is_ranked_to_devices_in_the_group_before_those_still_waiting_for_it() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, me, mut group, _) = channel_with_group(&owner, &mut owner_client).await;
    let mut inside = vec![owner.device.public()];
    let mut waiting = Vec::new();
    // Everyone who joins stays connected.
    let mut people: Vec<(Person, Client)> = Vec::new();
    for committed in [false, true] {
        // Each order is chance: people join until one shows the difference
        // to the order the server would give if it took everyone for a
        // member of the group, then if it took no commit into account.
        loop {
            let code = format!("next{}", people.len());
            let next = joined(&server, &owner, &mut owner_client, code.as_bytes()).await;
            let head = owner_client.head().await.sequence;
            let told = owner_client
                .event_where(|e| match e {
                    pb::event::Event::GroupBehind(g) if g.head_sequence == head => Some(g.ranked),
                    _ => None,
                })
                .await;
            assert_eq!(told, ranks(channel, head, &inside, &waiting));
            let others = [&inside[1..], &waiting].concat();
            let mistaken = if committed {
                ranks(channel, head, &inside[..1], &others)
            } else {
                ranks(channel, head, &[&inside[..], &waiting].concat(), &[])
            };
            waiting.push(next.0.device.public());
            people.push(next);
            if told != mistaken {
                break;
            }
        }
        if committed {
            break;
        }
        // The owner's commit adds everyone.
        let mut packages = std::collections::BTreeMap::new();
        for (person, _) in &people {
            let package = device(person).key_package().unwrap();
            packages.insert(person.device.public(), package);
        }
        let entries = owner_client.entries().await.unwrap();
        let readers = readers_at(&entries, channel, owner_client.head().await.sequence);
        commit_to(
            &mut owner_client,
            &me,
            &mut group,
            channel,
            &readers,
            &packages,
        )
        .await;
        inside.append(&mut waiting);
    }
}

#[tokio::test]
async fn a_welcome_for_a_channel_shown_now_is_served_while_other_welcomes_wait() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, ..) = channel_with_group(&owner, &mut owner_client).await;
    let (bob, mut first) = joined(&server, &owner, &mut owner_client, b"bob").await;
    let (mut second, _) = Client::login(&server, &bob).await;
    // Every large reply in use.
    let held = server.app.replies.hold_large_replies(16).await;
    let ask = |open| {
        Request::GetWelcome(pb::GetWelcome {
            channel,
            epoch: 99,
            group: 0,
            open,
        })
    };
    // Events still arrive meanwhile; only the reply waits.
    async fn response(client: &mut Client) -> pb::Response {
        loop {
            if let Frame::Response(r) = client.frame().await {
                return r;
            }
        }
    }
    send_only(&mut first, ask(false)).await;
    let waiting =
        tokio::time::timeout(std::time::Duration::from_millis(500), response(&mut first)).await;
    assert!(
        waiting.is_err(),
        "answered while every slot was held: {waiting:?}"
    );
    let shown = second.request(ask(true)).await.unwrap_err();
    assert_eq!(code(&shown), ErrorCode::NotFound);
    drop(held);
    let answered = response(&mut first).await;
    assert_eq!(answered.request_id, 9_999);
}

// -- Threads and pin lists ----------------------------------------------------

impl Client {
    /// Sends a placeholder text (the server reads none) with `thread`,
    /// `pins` and `control` as given.
    async fn send_placed(
        &mut self,
        channel: u64,
        epoch: u64,
        envelope: Vec<u8>,
        thread: u64,
        pins: bool,
        control: bool,
    ) -> Result<u64, pb::Error> {
        self.request(Request::SendMessage(pb::SendMessage {
            payment: None,
            attach_secrets: vec![],
            channel,
            epoch,
            envelope,
            control,
            send_id: vec![],
            attachments: vec![],
            thread,
            pins,
            wake: None,
            webhook_post: 0,
            ..Default::default()
        }))
        .await
        .map(|r| match r {
            Reply::MessageAccepted(m) => m.id,
            other => panic!("unexpected reply {other:?}"),
        })
    }

    async fn history_of(&mut self, h: pb::GetHistory) -> Result<Vec<pb::StoredMessage>, pb::Error> {
        self.request(Request::GetHistory(h)).await.map(|r| match r {
            Reply::Messages(m) => m.messages,
            other => panic!("unexpected reply {other:?}"),
        })
    }
}

fn ids(messages: &[pb::StoredMessage]) -> Vec<u64> {
    messages.iter().map(|m| m.id).collect()
}

/// However many rows of keys lie over them, the newest messages come in one
/// answer, and the newest keys in another.
#[tokio::test]
async fn the_rows_that_carry_keys_are_read_apart() {
    let (server, owner, mut client) = founded_per_channel().await;
    let (channel, ..) = channel_with_group(&owner, &mut client).await;
    let insert = "INSERT INTO messages (space, channel, sender_device, epoch, envelope,
                                        server_time, control, thread)
         SELECT 0, $1, '\\x01', 1, '\\x02', 1700000000, $2, $4 FROM generate_series(1, $3)
         RETURNING id";
    let rows = async |control: bool, count: i32, thread: i64| -> Vec<u64> {
        let ids: Vec<i64> = sqlx::query_scalar(insert)
            .bind(channel as i64)
            .bind(control)
            .bind(count)
            .bind(thread)
            .fetch_all(&server.pool)
            .await
            .unwrap();
        let mut ids: Vec<u64> = ids.into_iter().map(|id| id as u64).collect();
        ids.sort_by(|a, b| b.cmp(a));
        ids
    };
    let texts = rows(false, 60, 0).await;
    let replies = rows(false, 2, texts[0] as i64).await;
    let keys = rows(true, 4_800, 0).await;
    let mut asked = async |h: pb::GetHistory| {
        let request = Request::GetHistory(pb::GetHistory { channel, ..h });
        match client.request(request).await.unwrap() {
            Reply::Messages(m) => (ids(&m.messages), m.control_apart),
            other => panic!("unexpected reply {other:?}"),
        }
    };
    let of = |control: pb::ControlRows, limit| pb::GetHistory {
        control: control.into(),
        limit,
        ..Default::default()
    };
    use pb::ControlRows::{Only, With, Without};
    assert_eq!(
        asked(of(Without, 50)).await,
        (texts[..50].to_vec(), true),
        "the newest messages"
    );
    assert_eq!(asked(of(Only, 100)).await, (keys[..100].to_vec(), true));
    assert_eq!(asked(of(With, 50)).await, (keys[..50].to_vec(), false));
    let older = pb::GetHistory {
        before: texts[49],
        ..of(Without, 50)
    };
    assert_eq!(asked(older).await, (texts[50..].to_vec(), true));
    let thread = |control| pb::GetHistory {
        thread: texts[0],
        ..of(control, 0)
    };
    assert_eq!(asked(thread(Without)).await, (replies, true));
    assert_eq!(asked(thread(Only)).await, (vec![], true));
    // Not where messages are named.
    let named = pb::GetHistory {
        ids: vec![keys[0]],
        ..of(Without, 0)
    };
    assert_eq!(asked(named).await, (vec![keys[0]], false));
}

/// Bob joins as a plain member and is added to `channel`'s group.
async fn bob_in_channel(
    server: &TestServer,
    owner: &Person,
    client: &mut Client,
    me: &Device,
    group: &mut Group,
    channel: u64,
) -> Client {
    client.submit_change(&owner.identity, invite(b"bob")).await;
    let bob = Person::new();
    let (mut bob_client, _) = Client::login(server, &bob).await;
    let entry = bob_client.entry(&bob.identity, join(&bob, b"bob")).await;
    bob_client.submit(entry).await.unwrap();
    bob_client
        .publish_packages(vec![device(&bob).key_package().unwrap()])
        .await
        .unwrap();
    let entries = client.entries().await.unwrap();
    let head = entries.len() as u64 - 1;
    let package = client.claim_package(&bob.device.public()).await.unwrap();
    commit_to(
        client,
        me,
        group,
        channel,
        &readers_at(&entries, channel, head),
        &[(bob.device.public(), package)].into(),
    )
    .await;
    bob_client
}

#[tokio::test]
async fn a_thread_and_the_pin_lists_list_apart_from_the_channel_with_reply_counts() {
    let (_server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let epoch = group.epoch();
    let root = client.send(channel, epoch, vec![1; 32]).await.unwrap();
    let quiet = client.send(channel, epoch, vec![2; 32]).await.unwrap();
    let first = client
        .send_placed(channel, epoch, vec![3; 32], root, false, false)
        .await
        .unwrap();
    let second = client
        .send_placed(channel, epoch, vec![4; 32], root, false, false)
        .await
        .unwrap();
    let pins = client
        .send_placed(channel, epoch, vec![5; 32], 0, true, false)
        .await
        .unwrap();
    let get = |thread: u64, pins: bool, ids: Vec<u64>| pb::GetHistory {
        channel,
        thread,
        pins,
        ids,
        ..Default::default()
    };

    // The channel itself: neither the replies nor the pin list, and the
    // root counts its replies.
    let top = client.history_of(get(0, false, vec![])).await.unwrap();
    let top: Vec<_> = top.into_iter().filter(|m| !m.control).collect();
    assert_eq!(ids(&top), [quiet, root]);
    let listed_root = &top[1];
    assert_eq!(listed_root.replies, 2);
    let last: i64 = sqlx::query_scalar("SELECT server_time FROM messages WHERE id = $1")
        .bind(second as i64)
        .fetch_one(&_server.pool)
        .await
        .unwrap();
    assert_eq!(listed_root.last_reply_at, last as u64);
    assert_eq!((top[0].replies, top[0].last_reply_at), (0, 0));

    // The thread: its replies alone, marked with it.
    let thread = client.history_of(get(root, false, vec![])).await.unwrap();
    assert_eq!(ids(&thread), [second, first]);
    assert!(thread.iter().all(|m| m.thread == root && !m.pins));

    // The pin lists alone, whatever thread is named, paged by `before`.
    let listed = client.history_of(get(root, true, vec![])).await.unwrap();
    assert_eq!(ids(&listed), [pins]);
    assert!(listed[0].pins);
    let older = client
        .history_of(pb::GetHistory {
            before: pins,
            ..get(0, true, vec![])
        })
        .await
        .unwrap();
    assert!(older.is_empty());

    // By id, whatever the thread, other filters ignored.
    let fetched = client
        .history_of(get(0, true, vec![first, root, 999_999]))
        .await
        .unwrap();
    assert_eq!(ids(&fetched), [first, root]);
    let err = client
        .history_of(get(0, false, (1..=51).collect()))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::Malformed);
}

/// A page of a channel's posts by activity: each with its replies and the
/// newest of them, and where the next page goes on.
async fn by_activity(
    client: &mut Client,
    channel: u64,
    before: u64,
    limit: u32,
) -> (Vec<(u64, u32, u64)>, u64) {
    let asked = Request::GetHistory(pb::GetHistory {
        channel,
        before,
        limit,
        by_activity: true,
        ..Default::default()
    });
    let Reply::Messages(page) = client.request(asked).await.unwrap() else {
        panic!("no messages")
    };
    let posts = page.messages.iter().filter(|m| !m.control);
    (
        posts.map(|m| (m.id, m.replies, m.last_reply)).collect(),
        page.next,
    )
}

#[tokio::test]
async fn posts_list_by_their_last_reply_a_page_at_a_time_however_many_replies_one_has() {
    let (server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let epoch = group.epoch();
    let mut posts = vec![];
    for n in 0..5 {
        posts.push(client.send(channel, epoch, vec![n; 32]).await.unwrap());
    }
    // More replies to the first than a page of four messages holds.
    let mut last = 0;
    for _ in 0..12 {
        last = client
            .send_placed(channel, epoch, vec![9; 32], posts[0], false, false)
            .await
            .unwrap();
    }
    client
        .send_placed(channel, epoch, vec![8; 32], 0, true, false)
        .await
        .unwrap();
    let one = |i: usize| (posts[i], 0, 0);
    let first = (posts[0], 12, last);
    assert_eq!(
        by_activity(&mut client, channel, 0, 4).await,
        (vec![first, one(4), one(3), one(2)], posts[2])
    );
    assert_eq!(
        by_activity(&mut client, channel, 0, 50).await,
        (vec![first, one(4), one(3), one(2), one(1)], 0)
    );
    // A page goes on after the last reply of its last post, not after that.
    let (page, next) = by_activity(&mut client, channel, 0, 1).await;
    assert_eq!((page, next), (vec![first], last));
    let (page, next) = by_activity(&mut client, channel, next, 2).await;
    assert_eq!((page, next), (vec![one(4), one(3)], posts[3]));
    let (page, next) = by_activity(&mut client, channel, next, 2).await;
    assert_eq!((page, next), (vec![one(2), one(1)], 0));

    // Those deleted, posts and replies alike, count for nothing.
    sqlx::query("UPDATE messages SET deleted_hash = $3 WHERE id = $1 OR id = $2")
        .bind(last as i64)
        .bind(posts[4] as i64)
        .bind(vec![0u8; 32])
        .execute(&server.pool)
        .await
        .unwrap();
    let (page, _) = by_activity(&mut client, channel, 0, 2).await;
    assert_eq!(page[1], one(3));
    assert_eq!(
        (page[0].0, page[0].1 < 12, page[0].2 < last),
        (posts[0], true, true)
    );
}

impl Client {
    /// Sends a placeholder text marked as a headline in `thread`.
    async fn send_headline(
        &mut self,
        channel: u64,
        epoch: u64,
        thread: u64,
    ) -> Result<u64, pb::Error> {
        let request = Request::SendMessage(pb::SendMessage {
            channel,
            epoch,
            envelope: vec![9; 32],
            thread,
            headline: true,
            ..Default::default()
        });
        self.request(request).await.map(|r| match r {
            Reply::MessageAccepted(m) => m.id,
            other => panic!("unexpected reply {other:?}"),
        })
    }
}

#[tokio::test]
async fn headlines_of_many_threads_come_at_once_and_count_as_no_reply() {
    let (_server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let epoch = group.epoch();
    let mut roots = vec![];
    let mut replies = vec![];
    let mut headlines = vec![];
    for n in 0..2 {
        let root = client.send(channel, epoch, vec![n; 32]).await.unwrap();
        roots.push(root);
        headlines.push(client.send_headline(channel, epoch, root).await.unwrap());
        replies.push(
            client
                .send_placed(channel, epoch, vec![3; 32], root, false, false)
                .await
                .unwrap(),
        );
        headlines.push(client.send_headline(channel, epoch, root).await.unwrap());
    }
    headlines.reverse();
    let of = |before, limit| pb::GetHistory {
        channel,
        headlines_of: roots.clone(),
        before,
        limit,
        // Every other filter is ignored.
        thread: roots[0],
        pins: true,
        by_activity: true,
        deletions: true,
        ..Default::default()
    };
    let listed = client.history_of(of(0, 0)).await.unwrap();
    assert_eq!(ids(&listed), headlines);
    assert!(listed.iter().all(|m| m.headline));
    let page = client.history_of(of(headlines[1], 2)).await.unwrap();
    assert_eq!(ids(&page), headlines[2..4]);

    let top = client
        .history_of(pb::GetHistory {
            channel,
            ids: roots.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(ids(&top), [roots[1], roots[0]]);
    for (root, reply) in top.iter().zip([replies[1], replies[0]]) {
        assert_eq!(
            (root.replies, root.last_reply, root.headline),
            (1, reply, false)
        );
    }
}

#[tokio::test]
async fn a_headline_moves_no_post_to_the_top() {
    let (_server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let epoch = group.epoch();
    let a = client.send(channel, epoch, vec![1; 32]).await.unwrap();
    let b = client.send(channel, epoch, vec![2; 32]).await.unwrap();
    client.send_headline(channel, epoch, a).await.unwrap();
    assert_eq!(
        by_activity(&mut client, channel, 0, 50).await,
        (vec![(b, 0, 0), (a, 0, 0)], 0)
    );
}

#[tokio::test]
async fn retention_keeps_a_headline_as_long_as_its_root() {
    let (server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let epoch = group.epoch();
    let root = client.send(channel, epoch, vec![1; 32]).await.unwrap();
    let reply = client
        .send_placed(channel, epoch, vec![2; 32], root, false, false)
        .await
        .unwrap();
    // The newest message too, whose place would stay in any case.
    let headline = client.send_headline(channel, epoch, root).await.unwrap();
    client
        .submit_change(
            &owner.identity,
            Change::SetCommunity(pb::SetCommunity {
                retention_days: Some(1),
                ..Default::default()
            }),
        )
        .await;
    let age = async |ids: Vec<i64>| {
        sqlx::query("UPDATE messages SET server_time = server_time - 3 * 86400 WHERE id = ANY($1)")
            .bind(ids)
            .execute(&server.pool)
            .await
            .unwrap();
        server
            .app
            .delivery
            .expire(&server.app.community)
            .await
            .unwrap();
    };
    let left = async || -> Vec<i64> {
        sqlx::query_scalar(
            "SELECT id FROM messages WHERE id = ANY($1) AND envelope <> '' ORDER BY id",
        )
        .bind(vec![root as i64, reply as i64, headline as i64])
        .fetch_all(&server.pool)
        .await
        .unwrap()
    };
    age(vec![root as i64, headline as i64]).await;
    assert_eq!(left().await, [root as i64, reply as i64, headline as i64]);

    // Without the reply both go.
    client.send(channel, epoch, vec![3; 32]).await.unwrap();
    age(vec![reply as i64]).await;
    assert_eq!(left().await, Vec::<i64>::new());
}

#[tokio::test]
async fn a_headline_outside_a_thread_is_malformed() {
    let (_server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let err = client
        .send_headline(channel, group.epoch(), 0)
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::Malformed);
}

#[tokio::test]
async fn headlines_of_51_threads_is_malformed() {
    let (_server, owner, mut client) = founded().await;
    let (channel, ..) = channel_with_group(&owner, &mut client).await;
    let of = |n: u64| pb::GetHistory {
        channel,
        headlines_of: (1..=n).collect(),
        ..Default::default()
    };
    assert!(client.history_of(of(50)).await.unwrap().is_empty());
    let err = client.history_of(of(51)).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::Malformed);
}

#[tokio::test]
async fn a_thread_roots_only_on_a_top_level_text_of_its_channel_and_pins_need_manage_messages() {
    let (server, owner, mut client) = founded_per_channel().await;
    let (channel, me, mut group, _) = channel_with_group(&owner, &mut client).await;
    let mut bob = bob_in_channel(&server, &owner, &mut client, &me, &mut group, channel).await;
    let (other, _, other_group, _) = {
        let other = client
            .submit_change(
                &owner.identity,
                Change::CreateChannel(pb::CreateChannel {
                    name: "other".into(),
                    ..Default::default()
                }),
            )
            .await;
        let entries = client.entries().await.unwrap();
        let founding = readers_at(&entries, other, 0).head;
        let mut g = me.create_group(other, 0, founding).unwrap();
        let readers = readers_at(&entries, other, other);
        commit_to(
            &mut client,
            &me,
            &mut g,
            other,
            &readers,
            &Default::default(),
        )
        .await;
        (other, (), g, ())
    };
    let epoch = group.epoch();
    let root = client.send(channel, epoch, vec![1; 32]).await.unwrap();
    let reply = client
        .send_placed(channel, epoch, vec![2; 32], root, false, false)
        .await
        .unwrap();
    let pins = client
        .send_placed(channel, epoch, vec![3; 32], 0, true, false)
        .await
        .unwrap();
    let control = client
        .send_as(channel, epoch, vec![4; 32], true)
        .await
        .unwrap();
    let elsewhere = client
        .send(other, other_group.epoch(), vec![5; 32])
        .await
        .unwrap();
    let before = client
        .history_of(pb::GetHistory {
            channel,
            thread: root,
            ..Default::default()
        })
        .await
        .unwrap()
        .len();

    for (what, thread) in [
        ("a reply", reply),
        ("a pin list", pins),
        ("a control message", control),
        ("another channel's", elsewhere),
        ("no message", 999_999),
    ] {
        let err = bob
            .send_placed(channel, epoch, vec![6; 32], thread, false, false)
            .await
            .unwrap_err();
        assert_eq!(code(&err), ErrorCode::NotFound, "{what}");
    }
    for (what, thread, pins, control) in [
        ("thread and control", root, false, true),
        ("pins and control", 0, true, true),
        ("pins in a thread", root, true, false),
    ] {
        let err = client
            .send_placed(channel, epoch, vec![6; 32], thread, pins, control)
            .await
            .unwrap_err();
        assert_eq!(code(&err), ErrorCode::Malformed, "{what}");
    }
    let err = client
        .request(Request::SendMessage(pb::SendMessage {
            channel,
            epoch,
            envelope: vec![6; 32],
            attachments: vec![vec![1; 16]],
            pins: true,
            ..Default::default()
        }))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::Malformed, "pins with files");
    let thread = client
        .history_of(pb::GetHistory {
            channel,
            thread: root,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(thread.len(), before, "refused replies store nothing");

    // Bob may reply in a thread, but not send a pin list until he may
    // manage messages.
    bob.send_placed(channel, epoch, vec![7; 32], root, false, false)
        .await
        .unwrap();
    let err = bob
        .send_placed(channel, epoch, vec![8; 32], 0, true, false)
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    client
        .submit_change(
            &owner.identity,
            Change::SetOverwrite(pb::SetOverwrite {
                target: Some(pb::set_overwrite::Target::Channel(channel)),
                subject: Some(pb::set_overwrite::Subject::Role(
                    moose_core::community::EVERYONE,
                )),
                allow: moose_core::permissions::Permissions::MANAGE_MESSAGES.0,
                deny: 0,
            }),
        )
        .await;
    bob.send_placed(channel, epoch, vec![8; 32], 0, true, false)
        .await
        .unwrap();
}

#[tokio::test]
async fn threads_and_pin_lists_are_refused_in_a_conversation() {
    let (server, owner, mut client) = founded().await;
    make_home_account(&server, &owner, "owner").await;
    let space = client.create_space(pb::SpaceKind::Group).await.unwrap();
    client.open_space(space).await.unwrap();
    client
        .submit(found_conversation(&owner, pb::SpaceKind::Group))
        .await
        .unwrap();
    for (thread, pins) in [(1, false), (0, true)] {
        let err = client
            .send_placed(1, 0, vec![1; 32], thread, pins, false)
            .await
            .unwrap_err();
        assert_eq!(code(&err), ErrorCode::Malformed);
    }
}

#[tokio::test]
async fn deleting_a_root_deletes_its_thread_and_retention_keeps_a_root_while_its_thread_is_recent()
{
    let (server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let epoch = group.epoch();
    let doomed = client.send(channel, epoch, vec![1; 32]).await.unwrap();
    let doomed_reply = client
        .send_placed(channel, epoch, vec![2; 32], doomed, false, false)
        .await
        .unwrap();
    let kept = client.send(channel, epoch, vec![3; 32]).await.unwrap();
    let kept_reply = client
        .send_placed(channel, epoch, vec![4; 32], kept, false, false)
        .await
        .unwrap();
    client
        .submit_change(
            &owner.identity,
            Change::DeleteMessage(pb::DeleteMessage {
                channel,
                message_id: doomed.to_be_bytes().to_vec(),
            }),
        )
        .await;
    let left: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM messages WHERE id = ANY($1) ORDER BY id")
            .bind(vec![
                doomed as i64,
                doomed_reply as i64,
                kept as i64,
                kept_reply as i64,
            ])
            .fetch_all(&server.pool)
            .await
            .unwrap();
    assert_eq!(left, [kept as i64, kept_reply as i64]);

    // A day's retention: the old root stays while its reply is recent; an
    // old root whose replies are old goes with them.
    let old_root = client.send(channel, epoch, vec![5; 32]).await.unwrap();
    let old_reply = client
        .send_placed(channel, epoch, vec![6; 32], old_root, false, false)
        .await
        .unwrap();
    client
        .submit_change(
            &owner.identity,
            Change::SetCommunity(pb::SetCommunity {
                retention_days: Some(1),
                ..Default::default()
            }),
        )
        .await;
    sqlx::query("UPDATE messages SET server_time = server_time - 2 * 86400 WHERE id = ANY($1)")
        .bind(vec![kept as i64, old_root as i64, old_reply as i64])
        .execute(&server.pool)
        .await
        .unwrap();
    server
        .app
        .delivery
        .expire(&server.app.community)
        .await
        .unwrap();
    let left: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM messages WHERE id = ANY($1) ORDER BY id")
            .bind(vec![
                kept as i64,
                kept_reply as i64,
                old_root as i64,
                old_reply as i64,
            ])
            .fetch_all(&server.pool)
            .await
            .unwrap();
    // Of the newest its place stays, so that its number is known as given.
    assert_eq!(left, [kept as i64, kept_reply as i64, old_reply as i64]);
    let emptied: bool = sqlx::query_scalar(
        "SELECT envelope = '' AND deleted_hash IS NOT NULL FROM messages WHERE id = $1",
    )
    .bind(old_reply as i64)
    .fetch_one(&server.pool)
    .await
    .unwrap();
    assert!(emptied);
}

/// A server whose clock was set far ahead by mistake deletes nothing by its
/// age for an hour, in which its owner can put it right: no message past
/// its community's retention, and no device's way back in.
#[tokio::test]
async fn a_clock_set_ahead_deletes_nothing_by_its_age_for_an_hour() {
    let (server, owner, mut client) = founded().await;
    make_home_account(&server, &owner, "alice").await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let old = client
        .send(channel, group.epoch(), vec![1; 32])
        .await
        .unwrap();
    client
        .send(channel, group.epoch(), vec![2; 32])
        .await
        .unwrap();
    let retention = Change::SetCommunity(pb::SetCommunity {
        retention_days: Some(1),
        ..Default::default()
    });
    client.submit_change(&owner.identity, retention).await;
    let pool = server.pool.clone();
    server.stop().await;
    sqlx::query("UPDATE messages SET server_time = server_time - 2 * 86400 WHERE id = $1")
        .bind(old as i64)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO account_sessions (token_hash, name, expires_at)
         VALUES ('\\x01', 'alice', now() - interval '1 day')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let left = async || -> (i64, i64) {
        sqlx::query_as(
            "SELECT (SELECT count(*) FROM messages WHERE id = $1),
                    (SELECT count(*) FROM account_sessions)",
        )
        .bind(old as i64)
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    let looked_at = async |at: u64| {
        let kept = format!(r#"{{"at":{at}}}"#);
        let clock = moose_server::expiry::CLOCK;
        moose_server::db::set_setting(&pool, clock, kept.as_bytes())
            .await
            .unwrap();
    };
    // Its hourly upkeep is taken once at each start.
    looked_at(1).await;
    TestServer::start_on(pool.clone()).await.stop().await;
    assert_eq!(left().await, (1, 1));
    // An hour on, what the community counts on going does.
    let now = moose_server::gateway::now_seconds();
    let kept = format!(r#"{{"at":{now},"rest":{{"by":7200,"on":{now},"ran":3600}}}}"#);
    moose_server::db::set_setting(&pool, moose_server::expiry::CLOCK, kept.as_bytes())
        .await
        .unwrap();
    TestServer::start_on(pool.clone()).await.stop().await;
    assert_eq!(left().await, (0, 1));
    looked_at(moose_server::gateway::now_seconds()).await;
    TestServer::start_on(pool.clone()).await.stop().await;
    assert_eq!(left().await, (0, 0));
}

#[tokio::test]
async fn a_reply_stored_while_its_root_is_deleted_is_deleted_with_it() {
    let (server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let root = client
        .send(channel, group.epoch(), vec![1; 32])
        .await
        .unwrap();
    // A reply being stored: it holds its root as the server's send does,
    // and commits only once the deletion is waiting on that root.
    let mut reply = server.pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM messages WHERE id = $1 FOR SHARE")
        .bind(root as i64)
        .execute(&mut *reply)
        .await
        .unwrap();
    let store_reply = async {
        let mut waited = 0;
        while sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM pg_stat_activity
             WHERE datname = current_database() AND wait_event_type = 'Lock'
               AND query LIKE '%FROM messages%'",
        )
        .fetch_one(&server.pool)
        .await
        .unwrap()
            == 0
        {
            waited += 1;
            assert!(waited < 500, "the deletion never waited on the root");
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        sqlx::query(
            "INSERT INTO messages (space, channel, sender_device, epoch, envelope, server_time, thread)
             SELECT space, channel, sender_device, epoch, envelope, server_time, id
             FROM messages WHERE id = $1",
        )
        .bind(root as i64)
        .execute(&mut *reply)
        .await
        .unwrap();
        reply.commit().await.unwrap();
    };
    let delete = client.submit_change(
        &owner.identity,
        Change::DeleteMessage(pb::DeleteMessage {
            channel,
            message_id: root.to_be_bytes().to_vec(),
        }),
    );
    tokio::join!(delete, store_reply);
    let left: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM messages WHERE (id = $1 OR thread = $1) AND envelope <> ''",
    )
    .bind(root as i64)
    .fetch_one(&server.pool)
    .await
    .unwrap();
    assert_eq!(left, 0);
}

/// What is in no thread has thread 0.
#[tokio::test]
async fn a_deletion_that_names_no_message_is_refused_and_deletes_nothing() {
    let (server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    for n in 1..=3 {
        client
            .send(channel, group.epoch(), vec![n; 32])
            .await
            .unwrap();
    }
    let head = client.head().await.sequence;
    for id in [0, 1 << 63, u64::MAX] {
        let deletion = Change::DeleteMessage(pb::DeleteMessage {
            channel,
            message_id: id.to_be_bytes().to_vec(),
        });
        let entry = client.entry(&owner.identity, deletion).await;
        let refused = client.submit(entry).await.map(|_| id).unwrap_err();
        assert_eq!(code(&refused), ErrorCode::EntryRefused, "{id}: {refused:?}");
    }
    assert_eq!(client.head().await.sequence, head);
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM messages WHERE channel = $1")
        .bind(channel as i64)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(left, 3);
}

#[tokio::test]
async fn a_reply_sent_while_its_root_is_being_deleted_waits_and_is_refused() {
    let (server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let root = client
        .send(channel, group.epoch(), vec![1; 32])
        .await
        .unwrap();
    // A deletion under way: the root is locked and deleted, not yet
    // committed, while the reply is sent.
    let mut deletion = server.pool.begin().await.unwrap();
    sqlx::query("DELETE FROM messages WHERE id = $1")
        .bind(root as i64)
        .execute(&mut *deletion)
        .await
        .unwrap();
    let commit_once_waited_on = async {
        let mut waited = 0;
        while sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM pg_stat_activity
             WHERE datname = current_database() AND wait_event_type = 'Lock'
               AND query LIKE '%FROM messages%'",
        )
        .fetch_one(&server.pool)
        .await
        .unwrap()
            == 0
        {
            waited += 1;
            assert!(waited < 500, "the reply never waited on its root");
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        deletion.commit().await.unwrap();
    };
    let (sent, ()) = tokio::join!(
        client.send_placed(channel, group.epoch(), vec![2; 32], root, false, false),
        commit_once_waited_on,
    );
    assert_eq!(code(&sent.unwrap_err()), ErrorCode::NotFound);
    let replies: i64 = sqlx::query_scalar("SELECT count(*) FROM messages WHERE thread = $1")
        .bind(root as i64)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(replies, 0);
}

/// Only those that may commit hear of it, and it is bounded.
#[tokio::test]
async fn a_reader_asks_those_who_may_commit_to_be_added_anew() {
    let (server, owner, mut client) = founded().await;
    let (channel, ..) = channel_with_group(&owner, &mut client).await;
    let entry = client.entry(&owner.identity, invite(b"welcome")).await;
    client.submit(entry).await.unwrap();
    let (reader, other) = (Person::new(), Person::new());
    let mut peers = vec![];
    for person in [&reader, &other] {
        let (mut peer, _) = Client::login(&server, person).await;
        let entry = peer.entry(&person.identity, join(person, b"welcome")).await;
        peer.submit(entry).await.unwrap();
        let deny = Change::SetOverwrite(pb::SetOverwrite {
            target: Some(pb::set_overwrite::Target::Channel(channel)),
            subject: Some(pb::set_overwrite::Subject::Member(person.id().to_vec())),
            allow: 0,
            deny: moose_core::permissions::Permissions::SEND_MESSAGES.0,
        });
        client.submit_change(&owner.identity, deny).await;
        peers.push(peer);
    }
    let ask = |group| {
        Request::AddAnew(pb::AddAnew {
            group,
            ..Default::default()
        })
    };
    let (mut stranger, _) = Client::login(&server, &Person::new()).await;
    for (who, group, refused) in [
        (&mut stranger, channel, ErrorCode::NotPermitted),
        (&mut peers[0], channel + 1000, ErrorCode::NotFound),
    ] {
        let err = who.request(ask(group)).await.unwrap_err();
        assert_eq!(code(&err), refused);
    }
    let asks = moose_server::delivery::ADD_ANEW_ASKS as usize;
    for _ in 0..asks {
        peers[0].request(ask(channel)).await.unwrap();
        let told = client
            .event_where(|e| match e {
                pb::event::Event::ToAddAnew(a) => Some(a),
                _ => None,
            })
            .await;
        assert_eq!(
            (told.group, told.device, told.ranked),
            (
                channel,
                reader.device.public().to_vec(),
                vec![owner.device.public().to_vec()]
            )
        );
    }
    let err = peers[0].request(ask(channel)).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::RateLimited);
    // Another's count is their own, and so is each device's, up to what a
    // member's devices may together.
    peers[1].request(ask(channel)).await.unwrap();
    let together = moose_server::delivery::ADD_ANEW_ASKS_PER_MEMBER as usize;
    let more = (0..together / asks).map(|_| Person {
        identity: SigningKey::from_seed(&reader.identity.to_seed()),
        device: SigningKey::generate(),
        recovery: RecoveryKey::generate(),
    });
    let more: Vec<Person> = more.collect();
    let document = sign_document(
        &reader.identity,
        &DocumentContent {
            recovery: reader.recovery.public(),
            address: Address::parse("someone@home.example").unwrap(),
            display_name: "Someone".into(),
            devices: [&reader]
                .into_iter()
                .chain(&more)
                .map(|p| issue_device_certificate(&reader.identity, p.device.public(), "Laptop", 1))
                .collect(),
            revoked: vec![],
            version: 2,
        },
    );
    let update = Change::UpdateIdentity(pb::UpdateIdentity {
        document: Some(document.clone()),
    });
    let entry = peers[0].entry(&reader.identity, update).await;
    peers[0].submit(entry).await.unwrap();
    let mut taken = asks;
    for laptop in &more {
        let (mut laptop, ready) = Client::login_with(&server, laptop, document.clone()).await;
        ready.unwrap();
        for _ in 0..asks {
            match laptop.request(ask(channel)).await {
                Ok(_) => taken += 1,
                Err(e) => assert_eq!(code(&e), ErrorCode::RateLimited),
            }
        }
    }
    assert_eq!(taken, together);
    for peer in &mut peers {
        peer.request(Request::GetHead(pb::GetHead::default()))
            .await
            .unwrap();
        let told = |e: &pb::Event| matches!(e.event, Some(pb::event::Event::ToAddAnew(_)));
        assert!(!peer.events.iter().any(told));
    }
}

// -- Sealed sending (decision record 0006) -----------------------------------

use moose_core::tokens::{Blinded, Class, Token};

/// Tokens fetched for each `(class, channel, count)`, unblinded against
/// the key the answer names; an empty list where none were issued.
async fn fetch_tokens(
    client: &mut Client,
    batches: &[(Class, u64, usize)],
) -> (pb::SendTokens, Vec<Vec<Token>>) {
    let blinded: Vec<Blinded> = batches.iter().map(|&(_, _, n)| Blinded::new(n)).collect();
    let reply = client
        .request(Request::GetSendTokens(pb::GetSendTokens {
            batches: batches
                .iter()
                .zip(&blinded)
                .map(|(&(class, channel, _), b)| pb::TokenBatch {
                    class: class.to_u32(),
                    channel,
                    blinded: b.blinded.clone(),
                })
                .collect(),
        }))
        .await
        .unwrap();
    let Reply::SendTokens(answer) = reply else {
        panic!("unexpected reply {reply:?}");
    };
    let key: [u8; 32] = answer.key.as_slice().try_into().unwrap();
    let tokens = batches
        .iter()
        .zip(blinded)
        .zip(&answer.batches)
        .map(|((&(class, channel, _), b), issued)| {
            if issued.evaluated.is_empty() {
                return vec![];
            }
            let (rights, period) = (answer.rights, answer.period);
            let info = moose_core::tokens::info(client.space, class, channel, rights, period);
            b.finish(&key, &info, &issued.evaluated, &issued.proof)
                .unwrap()
        })
        .collect();
    (answer, tokens)
}

fn payment(answer: &pb::SendTokens, tokens: &[Token]) -> pb::TokenPayment {
    pb::TokenPayment {
        rights: answer.rights,
        period: answer.period,
        tokens: tokens
            .iter()
            .map(|t| pb::SendToken {
                input: t.input.to_vec(),
                output: t.output.clone(),
            })
            .collect(),
    }
}

/// Posts `request` to `/v1/sealed` with no session.
async fn sealed(server: &TestServer, request: Request) -> Result<Reply, pb::Error> {
    sealed_in(server, 0, request).await
}

async fn sealed_in(server: &TestServer, space: u64, request: Request) -> Result<Reply, pb::Error> {
    let frame = pb::ClientFrame {
        request_id: 5,
        space,
        request: Some(request),
    };
    let response = reqwest::Client::new()
        .post(format!("http://{}/v1/sealed", server.addr))
        .body(frame.encode_to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 200);
    assert_eq!(response.headers()["access-control-allow-origin"], "*");
    let frame = pb::ServerFrame::decode(response.bytes().await.unwrap()).unwrap();
    let Some(Frame::Response(r)) = frame.frame else {
        panic!("unexpected frame {frame:?}");
    };
    match r.result.unwrap() {
        Reply::Error(e) => Err(e),
        other => Ok(other),
    }
}

fn sealed_text(
    channel: u64,
    epoch: u64,
    envelope: Vec<u8>,
    send_id: Vec<u8>,
    payment: pb::TokenPayment,
) -> Request {
    Request::SendMessage(pb::SendMessage {
        channel,
        epoch,
        envelope,
        send_id,
        payment: Some(payment),
        ..Default::default()
    })
}

/// A sealed message that names people shows a token for it, spent with the
/// message's own: one alone is refused, as is another class's, and one spent.
#[tokio::test]
async fn a_sealed_mention_is_paid_with_a_token_of_its_own() {
    let (server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let epoch = group.epoch();
    let (answer, tokens) = fetch_tokens(
        &mut client,
        &[
            (Class::Send, channel, 4),
            (Class::Mention, 0, 2),
            (Class::MentionAll, channel, 1),
        ],
    )
    .await;
    let everyone = pb::Wake {
        everyone: true,
        ..Default::default()
    };
    let named = pb::Wake {
        identities: vec![owner.id().to_vec()],
        ..Default::default()
    };
    let text = |n: usize, wake: Option<pb::Wake>, mention: &Token| {
        Request::SendMessage(pb::SendMessage {
            channel,
            epoch,
            envelope: vec![1; 64],
            send_id: vec![u8::try_from(n).unwrap(); 16],
            payment: Some(payment(&answer, &tokens[0][n..n + 1])),
            mention_payment: Some(payment(&answer, std::slice::from_ref(mention))),
            wake,
            ..Default::default()
        })
    };
    let spent = async || {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM spent_tokens")
            .fetch_one(&server.pool)
            .await
            .unwrap()
    };
    // Names nobody, or is paid with a token for something else.
    let err = sealed(&server, text(0, None, &tokens[1][0]))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::Malformed);
    let err = sealed(&server, text(0, Some(named.clone()), &tokens[0][3]))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    assert_eq!(spent().await, 0);
    sealed(&server, text(0, Some(named.clone()), &tokens[1][0]))
        .await
        .unwrap();
    assert_eq!(spent().await, 2);
    let err = sealed(&server, text(1, Some(named), &tokens[1][0]))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    // For everyone with either: the lesser token wakes fewer.
    sealed(&server, text(1, Some(everyone.clone()), &tokens[2][0]))
        .await
        .unwrap();
    sealed(&server, text(2, Some(everyone), &tokens[1][1]))
        .await
        .unwrap();
    assert_eq!(spent().await, 6);
}

/// The tokens that let a member wake others without saying who they are run
/// out within the hour, and one who may not mention everyone gets none for it.
#[tokio::test]
async fn mention_tokens_are_few_and_only_for_who_may_mention() {
    let (server, owner, mut client) = founded().await;
    let (channel, _me, _group, _) = channel_with_group(&owner, &mut client).await;
    let mut given = 0;
    for _ in 0..12 {
        let (_, tokens) = fetch_tokens(&mut client, &[(Class::Mention, 0, 8)]).await;
        given += tokens[0].len();
    }
    assert!((16..=64).contains(&given), "{given} tokens");
    let (_, more) = fetch_tokens(&mut client, &[(Class::MentionAll, channel, 8)]).await;
    let (_, texts) = fetch_tokens(&mut client, &[(Class::Send, channel, 8)]).await;
    assert_eq!(more[0].len() % 8, 0);
    assert_eq!(texts[0].len(), 8, "texts still go");

    let erin = Person::new();
    let entry = client.entry(&owner.identity, invite(b"welcome")).await;
    client.submit(entry).await.unwrap();
    let (mut at_erin, _) = Client::login(&server, &erin).await;
    let entry = at_erin.entry(&erin.identity, join(&erin, b"welcome")).await;
    at_erin.submit(entry).await.unwrap();
    let (_, tokens) = fetch_tokens(
        &mut at_erin,
        &[(Class::Mention, 0, 1), (Class::MentionAll, channel, 1)],
    )
    .await;
    assert_eq!((tokens[0].len(), tokens[1].len()), (1, 0));
}

/// Told to update as one signed in is, and only a sender who paid is.
#[tokio::test]
async fn a_sealed_message_that_states_no_lifetime_is_refused_while_messages_disappear() {
    let (server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let timer = Change::SetCommunity(pb::SetCommunity {
        message_timer_seconds: Some(86_400),
        ..Default::default()
    });
    client.submit_change(&owner.identity, timer).await;
    let (answer, tokens) = fetch_tokens(&mut client, &[(Class::Send, channel, 1)]).await;
    let text = |payment, disappears_after| {
        Request::SendMessage(pb::SendMessage {
            channel,
            epoch: group.epoch(),
            envelope: vec![1; 100],
            send_id: vec![7; 16],
            payment: Some(payment),
            disappears_after,
            ..Default::default()
        })
    };
    let unpaid = sealed(&server, text(pb::TokenPayment::default(), None)).await;
    assert_ne!(code(&unpaid.unwrap_err()), ErrorCode::Unavailable);
    let pay = payment(&answer, &tokens[0]);
    let refused = sealed(&server, text(pay.clone(), None)).await;
    assert_eq!(code(&refused.unwrap_err()), ErrorCode::Unavailable);
    // The tokens still pay, for the same text from an app that knows.
    sealed(&server, text(pay, Some(86_400))).await.unwrap();
}

/// Whether `token` pays for a text `seconds` into the hour after the one it is of,
/// also where the group first has to follow the log.
async fn pays_next_hour(
    server: &TestServer,
    channel: u64,
    epoch: u64,
    (answer, token): (&pb::SendTokens, &Token),
    seconds: u64,
) -> bool {
    use moose_server::delivery::Sender;
    let m = pb::SendMessage {
        channel,
        epoch,
        envelope: vec![1; 64],
        send_id: token.input[..16].to_vec(),
        payment: Some(payment(answer, std::slice::from_ref(token))),
        ..Default::default()
    };
    let app = &server.app;
    let now = (answer.period + 1) * moose_core::tokens::PERIOD_SECONDS + seconds;
    let sender = Sender::Sealed(&app.tokens);
    match app.delivery.send(&app.community, sender, &m, now).await {
        Ok(_) => true,
        Err(moose_server::community::Failure::Refused(e)) => {
            assert!(matches!(
                e.code,
                ErrorCode::StaleToken | ErrorCode::GroupBehind
            ));
            e.code == ErrorCode::GroupBehind
        }
        Err(e) => panic!("{e:?}"),
    }
}

/// Whose they are can't be told, so the hour after is cut for all.
#[tokio::test]
async fn tokens_end_five_minutes_into_the_next_hour_once_an_account_was_suspended() {
    let (server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let epoch = group.epoch();
    let (answer, tokens) = fetch_tokens(&mut client, &[(Class::Send, channel, 5)]).await;
    let pays = async |n: usize, seconds| {
        pays_next_hour(&server, channel, epoch, (&answer, &tokens[0][n]), seconds).await
    };
    assert!(pays(0, 3_599).await);
    // One suspended before they were issued had none of them.
    make_strangers_account(&server, &Person::new(), "eve").await;
    sqlx::query("UPDATE home_accounts SET suspended_at = now() - interval '3 hours'")
        .execute(&server.pool)
        .await
        .unwrap();
    assert!(pays(1, 3_599).await);
    moose_server::operator::resume(&server.pool, "eve")
        .await
        .unwrap();
    moose_server::operator::suspend(&server.pool, "eve")
        .await
        .unwrap();
    assert!(pays(2, 299).await);
    assert!(!pays(3, 300).await);
    moose_server::operator::resume(&server.pool, "eve")
        .await
        .unwrap();
    assert!(pays(4, 3_599).await);
}

#[tokio::test]
async fn tokens_end_five_minutes_into_the_next_hour_once_one_of_many_devices_was_removed() {
    use moose_core::identity::{
        DocumentContent, MAX_REVOKED, REVOKED_KEPT, issue_device_certificate, revoke_device,
        sign_document,
    };
    // At once, and with a later version that kept fewer of them.
    for (before, kept) in [(MAX_REVOKED, MAX_REVOKED), (REVOKED_KEPT + 5, REVOKED_KEPT)] {
        let (server, owner, mut client) = founded().await;
        let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
        let lost = SigningKey::generate();
        let certificate = |d| issue_device_certificate(&owner.identity, d, "Laptop", 1);
        let removed = (0..before).map(|_| SigningKey::generate().public());
        let mut document = DocumentContent {
            recovery: owner.recovery.public(),
            address: moose_core::address::Address::parse("someone@home.example").unwrap(),
            display_name: "Someone".into(),
            devices: [owner.device.public(), lost.public()]
                .map(certificate)
                .to_vec(),
            revoked: removed.collect(),
            version: 2,
        };
        let update = |document: &DocumentContent| {
            Change::UpdateIdentity(pb::UpdateIdentity {
                document: Some(sign_document(&owner.identity, document)),
            })
        };
        client
            .submit_change(&owner.identity, update(&document))
            .await;
        let (answer, tokens) = fetch_tokens(&mut client, &[(Class::Send, channel, 2)]).await;
        revoke_device(&mut document, &lost.public());
        document.revoked.drain(..document.revoked.len() - kept);
        document.version += 1;
        client
            .submit_change(&owner.identity, update(&document))
            .await;
        let (after, _) = fetch_tokens(&mut client, &[(Class::Send, channel, 1)]).await;
        assert_eq!(after.rights, answer.rights, "nothing says that one is gone");
        let epoch = group.epoch();
        for (n, seconds, pays) in [(0, 299, true), (1, 300, false)] {
            let token = (&answer, &tokens[0][n]);
            let paid = pays_next_hour(&server, channel, epoch, token, seconds).await;
            assert_eq!(paid, pays, "{seconds}");
        }
    }
}

async fn spent_tokens(server: &TestServer) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM spent_tokens")
        .fetch_one(&server.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_sealed_message_is_paid_once_with_tokens_and_stored_with_no_sender() {
    let (server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let epoch = group.epoch();
    let (answer, mut tokens) = fetch_tokens(
        &mut client,
        &[(Class::Send, channel, 4), (Class::Control, channel, 2)],
    )
    .await;
    let (mut send, control) = (tokens.remove(0), tokens.remove(0));
    assert_eq!((send.len(), control.len()), (4, 2));

    // Stored with an empty sender device, and delivered to readers.
    let pay = payment(&answer, &send[..1]);
    let Reply::MessageAccepted(first) = sealed(
        &server,
        sealed_text(channel, epoch, vec![1; 100], vec![7; 16], pay.clone()),
    )
    .await
    .unwrap() else {
        panic!("not accepted");
    };
    let delivered = client
        .event_where(|e| match e {
            pb::event::Event::Message(m) if m.id == first.id => Some(m),
            _ => None,
        })
        .await;
    assert!(delivered.sender_device.is_empty());
    let stored = client.history(channel).await.unwrap();
    let row = stored.iter().find(|m| m.id == first.id).unwrap();
    assert!(row.sender_device.is_empty());
    assert_eq!(spent_tokens(&server).await, 1);

    // A retry (same send id) gets the stored acceptance though its token
    // is spent; the spent token is refused for any other message.
    let again = sealed(
        &server,
        sealed_text(channel, epoch, vec![2; 100], vec![7; 16], pay.clone()),
    )
    .await
    .unwrap();
    assert!(matches!(again, Reply::MessageAccepted(a) if a == first));
    // So does one that comes signed in.
    let signed = client
        .send_with_id(channel, epoch, vec![2; 100], vec![7; 16])
        .await
        .unwrap();
    assert_eq!(signed, first);
    let err = sealed(
        &server,
        sealed_text(channel, epoch, vec![2; 100], vec![8; 16], pay),
    )
    .await
    .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);

    // A refused send spends nothing: the same token pays once the epoch
    // is right.
    let next = payment(&answer, &send[1..2]);
    let err = sealed(
        &server,
        sealed_text(channel, epoch + 1, vec![3; 100], vec![9; 16], next.clone()),
    )
    .await
    .unwrap_err();
    assert_eq!(code(&err), ErrorCode::StaleEpoch);
    assert_eq!(spent_tokens(&server).await, 1);
    sealed(
        &server,
        sealed_text(channel, epoch, vec![3; 100], vec![9; 16], next),
    )
    .await
    .unwrap();
    assert_eq!(spent_tokens(&server).await, 2);

    // A message pays one token per 4 KiB begun: two for 4 KiB and a byte,
    // and neither one nor three will do.
    let two = &send[2..4];
    for wrong in [
        &two[..1],
        &[two[0].clone(), two[1].clone(), control[0].clone()][..],
    ] {
        let err = sealed(
            &server,
            sealed_text(
                channel,
                epoch,
                vec![4; 4097],
                vec![10; 16],
                payment(&answer, wrong),
            ),
        )
        .await
        .unwrap_err();
        assert_eq!(code(&err), ErrorCode::Malformed);
    }
    // Tokens of another class, or a token shown twice, don't pay.
    let err = sealed(
        &server,
        sealed_text(
            channel,
            epoch,
            vec![4; 100],
            vec![10; 16],
            payment(&answer, &control[..1]),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    let err = sealed(
        &server,
        sealed_text(
            channel,
            epoch,
            vec![4; 4097],
            vec![10; 16],
            payment(&answer, &[two[0].clone(), two[0].clone()]),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(code(&err), ErrorCode::Malformed);
    sealed(
        &server,
        sealed_text(
            channel,
            epoch,
            vec![4; 4097],
            vec![10; 16],
            payment(&answer, two),
        ),
    )
    .await
    .unwrap();
    send.clear();

    // A control message pays with control tokens; pins go signed in.
    let control_message = Request::SendMessage(pb::SendMessage {
        channel,
        epoch,
        envelope: vec![5; 10],
        control: true,
        payment: Some(payment(&answer, &control[..1])),
        ..Default::default()
    });
    sealed(&server, control_message).await.unwrap();
    let pins = Request::SendMessage(pb::SendMessage {
        channel,
        epoch,
        envelope: vec![6; 10],
        pins: true,
        payment: Some(payment(&answer, &control[1..2])),
        ..Default::default()
    });
    let err = sealed(&server, pins).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::SendSignedIn);
    // Signed-in requests carry no payment.
    let err = client
        .request(sealed_text(
            channel,
            epoch,
            vec![1; 10],
            vec![],
            payment(&answer, &[]),
        ))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::Malformed);
}

#[tokio::test]
async fn tokens_go_stale_when_rights_narrow_or_their_period_passes_and_name_one_channel() {
    // Per-channel groups, so a second channel leaves the first's alone.
    let (server, owner, mut client) = founded_per_channel().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let epoch = group.epoch();
    let other = client
        .submit_change(
            &owner.identity,
            Change::CreateChannel(pb::CreateChannel {
                name: "other".into(),
                ..Default::default()
            }),
        )
        .await;
    let (answer, mut tokens) = fetch_tokens(
        &mut client,
        &[(Class::Send, channel, 3), (Class::Send, other, 1)],
    )
    .await;
    let (send, elsewhere) = (tokens.remove(0), tokens.remove(0));

    // Another channel's token doesn't pay; one claiming a period not open
    // now (the next, or two back) is stale.
    let err = sealed(
        &server,
        sealed_text(
            channel,
            epoch,
            vec![1; 10],
            vec![1; 16],
            payment(&answer, &elsewhere),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    let mut later = payment(&answer, &send[..1]);
    later.period += 1;
    let err = sealed(
        &server,
        sealed_text(channel, epoch, vec![1; 10], vec![1; 16], later),
    )
    .await
    .unwrap_err();
    assert_eq!(code(&err), ErrorCode::StaleToken);
    let mut old = payment(&answer, &send[..1]);
    old.period -= 2;
    let err = sealed(
        &server,
        sealed_text(channel, epoch, vec![1; 10], vec![1; 16], old),
    )
    .await
    .unwrap_err();
    assert_eq!(code(&err), ErrorCode::StaleToken);
    // An edit to a channel may narrow rights: tokens from before it are
    // stale everywhere, and new ones pay.
    client
        .submit_change(
            &owner.identity,
            Change::EditChannel(pb::EditChannel {
                channel: other,
                name: Some("renamed".into()),
                ..Default::default()
            }),
        )
        .await;
    let err = sealed(
        &server,
        sealed_text(
            channel,
            epoch,
            vec![1; 10],
            vec![1; 16],
            payment(&answer, &send[..1]),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(code(&err), ErrorCode::StaleToken);
    assert_eq!(spent_tokens(&server).await, 0);
    let (fresh, tokens) = fetch_tokens(&mut client, &[(Class::Send, channel, 1)]).await;
    assert!(fresh.rights > answer.rights);
    sealed(
        &server,
        sealed_text(
            channel,
            epoch,
            vec![1; 10],
            vec![1; 16],
            payment(&fresh, &tokens[0]),
        ),
    )
    .await
    .unwrap();

    // Slow mode is judged by sender, so a channel with it takes texts
    // signed in only.
    client
        .submit_change(
            &owner.identity,
            Change::EditChannel(pb::EditChannel {
                channel,
                slowmode_seconds: Some(30),
                ..Default::default()
            }),
        )
        .await;
    let (slow, tokens) = fetch_tokens(&mut client, &[(Class::Send, channel, 1)]).await;
    assert!(tokens[0].is_empty(), "no token is given for a text there");
    let err = sealed(
        &server,
        sealed_text(
            channel,
            epoch,
            vec![1; 10],
            vec![2; 16],
            payment(&slow, &tokens[0]),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(code(&err), ErrorCode::SendSignedIn);
}

#[tokio::test]
async fn tokens_are_issued_only_where_a_signed_in_request_would_be_taken() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, _me, _group, _) = channel_with_group(&owner, &mut owner_client).await;
    owner_client
        .submit_change(&owner.identity, invite(b"welcome"))
        .await;
    let (carol, outsider) = (Person::new(), Person::new());
    let (mut carol_client, _) = Client::login(&server, &carol).await;
    let carol_join = carol_client
        .entry(&carol.identity, join(&carol, b"welcome"))
        .await;
    carol_client.submit(carol_join).await.unwrap();
    owner_client
        .submit_change(
            &owner.identity,
            Change::Timeout(pb::Timeout {
                member: carol.id().to_vec(),
                until: now() + 600,
                ..Default::default()
            }),
        )
        .await;
    // Timed out: she may not send, nor upload, and her control messages go
    // signed in, so they are counted.
    let asked = [
        (Class::Send, channel, 2),
        (Class::SendFiles, channel, 2),
        (Class::Control, channel, 2),
        (Class::Upload, 0, 2),
    ];
    let (_, tokens) = fetch_tokens(&mut carol_client, &asked).await;
    assert_eq!(
        tokens.iter().map(Vec::len).collect::<Vec<_>>(),
        [0, 0, 0, 0]
    );
    // Someone who isn't a member gets none.
    let (mut outsider_client, _) = Client::login(&server, &outsider).await;
    let (_, tokens) = fetch_tokens(&mut outsider_client, &asked).await;
    assert!(tokens.iter().all(Vec::is_empty));
    // The owner gets every batch.
    let (_, tokens) = fetch_tokens(&mut owner_client, &asked).await;
    assert_eq!(
        tokens.iter().map(Vec::len).collect::<Vec<_>>(),
        [2, 2, 2, 2]
    );

    // Malformed asks: an upload batch naming a channel, a channel batch
    // naming none, an unknown class, too many batches or inputs.
    for batches in [
        vec![(4, channel, 1)],
        vec![(1, 0, 1)],
        vec![(9, channel, 1)],
        vec![(1, channel, 1); 9],
        vec![(1, channel, 65)],
        vec![(1, channel, 0)],
    ] {
        let err = owner_client
            .request(Request::GetSendTokens(pb::GetSendTokens {
                batches: batches
                    .into_iter()
                    .map(|(class, channel, n)| pb::TokenBatch {
                        class,
                        channel,
                        blinded: Blinded::new(n).blinded,
                    })
                    .collect(),
            }))
            .await
            .unwrap_err();
        assert_eq!(code(&err), ErrorCode::Malformed);
    }
}

#[tokio::test]
async fn a_timed_out_member_stores_little_that_nobody_sees() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, me, mut group, _) = channel_with_group(&owner, &mut owner_client).await;
    owner_client
        .submit_change(&owner.identity, invite(b"welcome"))
        .await;
    let carol = Person::new();
    let (mut carol_client, _) = Client::login(&server, &carol).await;
    let carol_join = carol_client
        .entry(&carol.identity, join(&carol, b"welcome"))
        .await;
    carol_client.submit(carol_join).await.unwrap();
    let head = owner_client
        .submit_change(
            &owner.identity,
            Change::Timeout(pb::Timeout {
                member: carol.id().to_vec(),
                until: now() + 600,
                ..Default::default()
            }),
        )
        .await;
    carol_client
        .publish_packages(vec![device(&carol).key_package().unwrap()])
        .await
        .unwrap();
    let package = owner_client
        .claim_package(&carol.device.public())
        .await
        .unwrap();
    let entries = owner_client.entries().await.unwrap();
    commit_to(
        &mut owner_client,
        &me,
        &mut group,
        channel,
        &readers_at(&entries, channel, head),
        &[(carol.device.public(), package)].into_iter().collect(),
    )
    .await;
    let epoch = group.epoch();
    let control = |bytes: usize| {
        Request::SendMessage(pb::SendMessage {
            channel,
            epoch,
            envelope: vec![5; bytes],
            control: true,
            ..Default::default()
        })
    };
    // The keys her devices ask for and answer with still go,
    for _ in 0..31 {
        carol_client.request(control(64 * 1024)).await.unwrap();
    }
    // and not much more; the others are not held back.
    let mut refused = None;
    for _ in 0..20 {
        refused = carol_client.request(control(4 * 1024)).await.err();
        if refused.is_some() {
            break;
        }
    }
    assert_eq!(code(&refused.unwrap()), ErrorCode::RateLimited);
    for _ in 0..40 {
        owner_client.request(control(64 * 1024)).await.unwrap();
    }
}

#[tokio::test]
async fn tokens_past_the_free_batches_spend_the_store_allowance() {
    let (_server, owner, mut client) = founded().await;
    let (channel, _me, _group, _) = channel_with_group(&owner, &mut client).await;
    // Of a class that the hourly limit of texts doesn't count.
    // 64 MiB an hour is 16,384 tokens of 4 KiB; the first 4 are free.
    let batch = [(Class::Control, channel, 64); 8];
    let mut issued = 0;
    for _ in 0..33 {
        let (_, tokens) = fetch_tokens(&mut client, &batch).await;
        issued += tokens.iter().map(Vec::len).sum::<usize>();
    }
    assert!(issued >= 16_384, "{issued}");
    assert!(issued < 33 * 8 * 64, "{issued}");
    // Spent: the next batch is refused.
    let (_, tokens) = fetch_tokens(&mut client, &[(Class::Control, channel, 64)]).await;
    assert!(tokens[0].is_empty());
}

#[tokio::test]
async fn a_sealed_upload_is_attached_and_removed_only_with_its_attach_secret() {
    let (server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let epoch = group.epoch();
    let (answer, mut tokens) = fetch_tokens(
        &mut client,
        &[(Class::Upload, 0, 4), (Class::SendFiles, channel, 3)],
    )
    .await;
    let (upload, files) = (tokens.remove(0), tokens.remove(0));
    let plain: Vec<u8> = (0..1_200_000u32).map(|i| (i % 251) as u8).collect();
    let file = File::of(&plain);
    let create = |tokens: &[Token]| {
        Request::CreateUpload(pb::CreateUpload {
            payment: Some(payment(&answer, tokens)),
            ..file.create(channel)
        })
    };
    // 1.2 MB sealed takes two upload tokens.
    let err = sealed(&server, create(&upload[..1])).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::Malformed);
    let Reply::UploadReady(ready) = sealed(&server, create(&upload[..2])).await.unwrap() else {
        panic!("no upload");
    };
    assert_eq!(ready.attach_secret.len(), 32);
    assert_eq!(put(&server, &ready, file.sealed.clone()).await, 204);
    let uploader: Vec<u8> = sqlx::query_scalar("SELECT uploader FROM blobs WHERE id = $1")
        .bind(&ready.blob)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_ne!(uploader, owner.id().to_vec());

    let with_files = |secret: Vec<u8>, send_id: u8| {
        Request::SendMessage(pb::SendMessage {
            channel,
            epoch,
            envelope: vec![1; 64],
            send_id: vec![send_id; 16],
            attachments: vec![ready.blob.clone()],
            attach_secrets: vec![secret],
            payment: Some(payment(
                &answer,
                &files[usize::from(send_id)..usize::from(send_id) + 1],
            )),
            ..Default::default()
        })
    };
    // Another secret attaches nothing, and spends nothing; the signed-in
    // owner can't attach or remove it either.
    let err = sealed(&server, with_files(vec![9; 32], 0))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotFound);
    let err = client
        .send_files(channel, epoch, vec![ready.blob.clone()])
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotFound);
    let err = client.remove_upload(&ready.blob).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotFound);
    // Its secret attaches it, and the file is served.
    sealed(&server, with_files(ready.attach_secret.clone(), 0))
        .await
        .unwrap();
    let (status, body, _) = fetch(&server, &ready.blob, &file.secret(), None).await;
    assert_eq!((status, body), (200, file.sealed.clone()));

    // Another sealed upload is removed with its secret alone.
    let Reply::UploadReady(second) = sealed(&server, create(&upload[2..4])).await.unwrap() else {
        panic!("no upload");
    };
    let remove = |secret: Vec<u8>| {
        Request::RemoveUpload(pb::RemoveUpload {
            blob: second.blob.clone(),
            attach_secret: secret,
        })
    };
    let err = sealed(&server, remove(vec![9; 32])).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotFound);
    sealed(&server, remove(second.attach_secret.clone()))
        .await
        .unwrap();
    let removed: bool = sqlx::query_scalar("SELECT removed FROM blobs WHERE id = $1")
        .bind(&second.blob)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert!(removed);
}

#[tokio::test]
async fn a_sealed_deletion_pays_as_a_reader_and_only_for_a_message_it_takes_back() {
    let (server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let epoch = group.epoch();
    let tagged = |secret: [u8; 32]| pb::SendMessage {
        channel,
        epoch,
        envelope: vec![1; 100],
        delete_tag: moose_core::deletion::tag(&secret).to_vec(),
        ..Default::default()
    };
    let deletion = |id: u64, secret: [u8; 32], payment| {
        Request::SendMessage(pb::SendMessage {
            channel,
            epoch,
            envelope: vec![2; 100],
            deletes: vec![pb::Deletion {
                id,
                secret: secret.to_vec(),
            }],
            payment: Some(payment),
            ..Default::default()
        })
    };
    let Reply::MessageAccepted(signed) = client
        .request(Request::SendMessage(tagged([9; 32])))
        .await
        .unwrap()
    else {
        panic!("not accepted");
    };
    let (answer, mut tokens) = fetch_tokens(&mut client, &[(Class::Send, channel, 3)]).await;
    let send = tokens.remove(0);
    let mut hidden = Vec::new();
    for (n, token) in [1u8, 2].into_iter().zip(&send) {
        let m = pb::SendMessage {
            payment: Some(payment(&answer, std::slice::from_ref(token))),
            ..tagged([n; 32])
        };
        let Reply::MessageAccepted(a) = sealed(&server, Request::SendMessage(m)).await.unwrap()
        else {
            panic!("not accepted");
        };
        hidden.push(a.id);
    }

    // Slow mode, where a sealed text is refused, lets one that takes a
    // message back through.
    client
        .submit_change(
            &owner.identity,
            Change::EditChannel(pb::EditChannel {
                channel,
                slowmode_seconds: Some(3600),
                ..Default::default()
            }),
        )
        .await;
    let (answer, mut tokens) = fetch_tokens(
        &mut client,
        &[(Class::Control, channel, 4), (Class::Send, channel, 1)],
    )
    .await;
    let (control, send) = (tokens.remove(0), tokens.remove(0));
    assert!(send.is_empty(), "no token is given for a text there");
    let pay = |n: usize| payment(&answer, &control[n..=n]);
    let Reply::MessageAccepted(gone) = sealed(&server, deletion(hidden[0], [1; 32], pay(0)))
        .await
        .unwrap()
    else {
        panic!("not accepted");
    };
    assert_eq!(gone.deleted, [hidden[0]]);
    let devices: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT sender_device FROM messages WHERE deletes IS NOT NULL")
            .fetch_all(&server.pool)
            .await
            .unwrap();
    assert_eq!(devices, [Vec::<u8>::new()]);

    // One that takes nothing back is a text, which the tokens of a reader
    // don't pay for.
    let err = sealed(&server, deletion(hidden[0], [1; 32], pay(1)))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::AlreadyDone);
    let (a, b) = tokio::join!(
        sealed(&server, deletion(hidden[1], [2; 32], pay(1))),
        sealed(&server, deletion(hidden[1], [2; 32], pay(2)))
    );
    assert!(a.is_ok() != b.is_ok(), "{a:?} {b:?}");

    // Whose device the server knows, only that member deletes.
    let err = sealed(&server, deletion(signed.id, [9; 32], pay(3)))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::SendSignedIn);
}

/// Its row stays only under a report, which a repeat that pays nothing must
/// not tell.
#[tokio::test]
async fn a_repeat_without_tokens_doesnt_tell_that_a_deleted_message_is_reported() {
    let (server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let wanted = [(Class::Send, channel, 3), (Class::Control, channel, 2)];
    let (answer, mut tokens) = fetch_tokens(&mut client, &wanted).await;
    let (send, control) = (tokens.remove(0), tokens.remove(0));
    let base = pb::SendMessage {
        channel,
        epoch: group.epoch(),
        envelope: vec![1; 100],
        ..Default::default()
    };
    let text = |n: u8, payment| {
        Request::SendMessage(pb::SendMessage {
            send_id: vec![n; 16],
            delete_tag: moose_core::deletion::tag(&[n; 32]).to_vec(),
            payment,
            ..base.clone()
        })
    };
    let mut refused = Vec::new();
    let mut reported = 0;
    for n in [1u8, 2] {
        let at = usize::from(n) - 1;
        let paid = text(n, Some(payment(&answer, &send[at..=at])));
        let Reply::MessageAccepted(stored) = sealed(&server, paid).await.unwrap() else {
            panic!("not accepted");
        };
        if n == 1 {
            reported = stored.id;
            sqlx::query(
                "INSERT INTO reports (space, channel, message, created_at) VALUES (0, $1, $2, $3)",
            )
            .bind(channel as i64)
            .bind(stored.id as i64)
            .bind(moose_server::gateway::now_seconds() as i64)
            .execute(&server.pool)
            .await
            .unwrap();
        }
        let deletion = pb::SendMessage {
            deletes: vec![pb::Deletion {
                id: stored.id,
                secret: vec![n; 32],
            }],
            payment: Some(payment(&answer, &control[at..=at])),
            ..base.clone()
        };
        sealed(&server, Request::SendMessage(deletion))
            .await
            .unwrap();
        let err = sealed(&server, text(n, None)).await.unwrap_err();
        refused.push((code(&err), err.message));
    }
    assert_eq!(refused[0], refused[1]);
    let paid = text(1, Some(payment(&answer, &send[2..3])));
    let Reply::MessageAccepted(again) = sealed(&server, paid).await.unwrap() else {
        panic!("not accepted");
    };
    assert_eq!((again.id, again.deleted), (reported, vec![reported]));

    // Nor is one sent sealed and deleted stored when it comes again signed in.
    let Reply::MessageAccepted(again) = client.request(text(2, None)).await.unwrap() else {
        panic!("not accepted");
    };
    assert_eq!(again.deleted, [again.id]);
}

/// After a failover the hub may lack a text its sender still has, whose
/// send id every reader knows.
#[tokio::test]
async fn a_sealed_text_is_stored_once_whatever_another_member_stored_under_its_send_id() {
    let (server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let wanted = [(Class::Send, channel, 13), (Class::Control, channel, 2)];
    let (answer, mut tokens) = fetch_tokens(&mut client, &wanted).await;
    let (mut send, mut control) = (tokens.remove(0), tokens.remove(0));
    let mut place = async |m: pb::SendMessage| {
        let held = if m.deletes.is_empty() {
            &mut send
        } else {
            &mut control
        };
        let m = pb::SendMessage {
            channel,
            epoch: group.epoch(),
            payment: Some(payment(&answer, &[held.pop().unwrap()])),
            ..m
        };
        match sealed(&server, Request::SendMessage(m)).await.unwrap() {
            Reply::MessageAccepted(accepted) => accepted,
            other => panic!("unexpected reply {other:?}"),
        }
    };
    let tag = |secret: u8| moose_core::deletion::tag(&[secret; 32]).to_vec();
    for (n, theirs, held_by) in [
        (1, tag(100), "nothing: left there"),
        (2, vec![], "nothing: left there, without a tag"),
        (3, tag(100), "a report"),
        (4, tag(100), "a thread"),
    ] {
        let first = place(pb::SendMessage {
            envelope: vec![100 + n; 100],
            send_id: vec![n; 16],
            delete_tag: theirs,
            ..Default::default()
        })
        .await;
        if held_by == "a report" {
            sqlx::query(
                "INSERT INTO reports (space, channel, message, created_at) VALUES (0, $1, $2, $3)",
            )
            .bind(channel as i64)
            .bind(first.id as i64)
            .bind(moose_server::gateway::now_seconds() as i64)
            .execute(&server.pool)
            .await
            .unwrap();
        }
        if held_by == "a thread" {
            place(pb::SendMessage {
                envelope: vec![50; 100],
                thread: first.id,
                ..Default::default()
            })
            .await;
        }
        if held_by.starts_with("a ") {
            place(pb::SendMessage {
                envelope: vec![51; 100],
                deletes: vec![pb::Deletion {
                    id: first.id,
                    secret: vec![100; 32],
                }],
                ..Default::default()
            })
            .await;
        }
        let own = pb::SendMessage {
            envelope: vec![n; 100],
            send_id: vec![n; 16],
            delete_tag: tag(n),
            ..Default::default()
        };
        let stored = place(own.clone()).await;
        assert!(stored.deleted.is_empty(), "held by {held_by}");
        assert_eq!(place(own).await, stored, "held by {held_by}");
        let shown: Vec<u64> = client
            .history(channel)
            .await
            .unwrap()
            .iter()
            .filter(|m| m.envelope == vec![n; 100])
            .map(|m| m.id)
            .collect();
        assert_eq!(shown, [stored.id], "held by {held_by}");
    }
}

/// An app updated between two tries gives the second a deletion tag, and
/// may send signed in what it first sent sealed.
#[tokio::test]
async fn a_text_first_sent_before_there_were_tags_is_stored_once() {
    let (server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let wanted = [(Class::Send, channel, 1)];
    let (answer, tokens) = fetch_tokens(&mut client, &wanted).await;
    // Sealed, as a 0.6.0 server stored it.
    let sealed_old: i64 = sqlx::query_scalar(
        "INSERT INTO messages (space, channel, sender_device, epoch, envelope, server_time, control, send_id)
         VALUES (0, $1, '', $2, $3, $4, false, $5) RETURNING id",
    )
    .bind(channel as i64)
    .bind(group.epoch() as i64)
    .bind(vec![1u8; 100])
    .bind(moose_server::gateway::now_seconds() as i64)
    .bind(vec![7u8; 16])
    .fetch_one(&server.pool)
    .await
    .unwrap();
    // Signed in, the device shows the sender, so this server's rows do too.
    let signed_old = client
        .send_with_id(channel, group.epoch(), vec![1; 100], vec![8; 16])
        .await
        .unwrap()
        .id;
    let again = |id: u8, payment| {
        Request::SendMessage(pb::SendMessage {
            channel,
            epoch: group.epoch(),
            envelope: vec![2; 100],
            send_id: vec![id; 16],
            delete_tag: moose_core::deletion::tag(&[7; 32]).to_vec(),
            payment,
            ..Default::default()
        })
    };
    let paid = again(7, Some(payment(&answer, &tokens[0])));
    let answers = [
        sealed(&server, paid).await.unwrap(),
        client.request(again(7, None)).await.unwrap(),
        client.request(again(8, None)).await.unwrap(),
    ];
    let answered = answers.map(|r| match r {
        Reply::MessageAccepted(accepted) => accepted.id,
        other => panic!("unexpected reply {other:?}"),
    });
    assert_eq!(answered, [sealed_old as u64, sealed_old as u64, signed_old]);
}

/// A community with a channel whose group stands, at the epoch given, and
/// two members signed in who read it.
async fn two_readers() -> (TestServer, [(Person, Client); 2], u64, u64) {
    let (server, owner, mut o) = founded().await;
    o.submit_change(&owner.identity, invite(b"welcome")).await;
    let alice = Person::new();
    let (mut a, _) = Client::login(&server, &alice).await;
    let joined = a.entry(&alice.identity, join(&alice, b"welcome")).await;
    a.submit(joined).await.unwrap();
    let create = Change::CreateChannel(pb::CreateChannel {
        name: "general".into(),
        ..Default::default()
    });
    let channel = o.submit_change(&owner.identity, create).await;
    let epoch = start_group(&mut o, &owner, channel).await;
    (server, [(owner, o), (alice, a)], channel, epoch)
}

async fn accepted(client: &mut Client, m: &pb::SendMessage) -> u64 {
    match client.request(Request::SendMessage(m.clone())).await {
        Ok(Reply::MessageAccepted(accepted)) => accepted.id,
        other => panic!("not accepted: {other:?}"),
    }
}

#[tokio::test]
async fn nothing_stored_or_passed_on_says_who_sent_a_community_s_control_messages() {
    let (server, [(owner, mut o), (alice, mut a)], channel, epoch) = two_readers().await;
    let control = |n: u8, send_id: Vec<u8>| pb::SendMessage {
        channel,
        epoch,
        envelope: vec![n; 32],
        control: true,
        send_id,
        ..Default::default()
    };
    // As apps send them, with no send id; and with one, which both happen to
    // use: each is stored, and each once however often it comes.
    let asks = accepted(&mut o, &control(1, vec![])).await;
    let hers = accepted(&mut a, &control(2, vec![7; 16])).await;
    let owners = accepted(&mut o, &control(3, vec![7; 16])).await;
    assert_ne!(hers, owners);
    assert_eq!(accepted(&mut a, &control(4, vec![7; 16])).await, hers);
    assert_eq!(accepted(&mut o, &control(5, vec![7; 16])).await, owners);
    // Also one that 0.14 stored, with its device.
    sqlx::query("UPDATE messages SET sender_device = $1, send_id = $2 WHERE id = $3")
        .bind(alice.device.public().to_vec())
        .bind(vec![7u8; 16])
        .bind(hers as i64)
        .execute(&server.pool)
        .await
        .unwrap();
    assert_eq!(accepted(&mut a, &control(6, vec![7; 16])).await, hers);
    assert_eq!(accepted(&mut o, &control(7, vec![7; 16])).await, owners);

    a.claim_keyring(channel, asks).await.unwrap();
    a.claim_keyring(channel, asks).await.unwrap();
    let err = o.claim_keyring(channel, asks).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::AlreadyDone);

    for id in [asks, owners] {
        let told = a
            .event_where(|e| match e {
                pb::event::Event::Message(m) if m.id == id => Some(m),
                _ => None,
            })
            .await;
        assert!(told.sender_device.is_empty() && told.control);
    }
    let rows: Vec<(i64, Vec<u8>)> =
        sqlx::query_as("SELECT id, sender_device FROM messages ORDER BY id")
            .fetch_all(&server.pool)
            .await
            .unwrap();
    let named = alice.device.public().to_vec();
    assert_eq!(
        rows,
        [
            (asks as i64, vec![]),
            (hers as i64, named),
            (owners as i64, vec![])
        ]
    );
    let claims: Vec<Vec<u8>> = sqlx::query_scalar("SELECT device_key FROM keyring_answers")
        .fetch_all(&server.pool)
        .await
        .unwrap();
    assert_eq!(claims.len(), 1);
    for key in [
        owner.id(),
        owner.device.public(),
        alice.id(),
        alice.device.public(),
    ] {
        assert!(!claims[0].windows(32).any(|w| w == key.as_bytes()));
    }
    // A text keeps its device, as slow mode asks for it.
    let text = pb::SendMessage {
        control: false,
        ..control(8, vec![8; 16])
    };
    let text = accepted(&mut o, &text).await;
    let device: Vec<u8> = sqlx::query_scalar("SELECT sender_device FROM messages WHERE id = $1")
        .bind(text as i64)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(device, owner.device.public().to_vec());
}

#[tokio::test]
async fn no_statistics_name_a_device_that_answered() {
    let (server, [_, (_, mut a)], channel, epoch) = two_readers().await;
    for n in 1..=4u8 {
        let request = a.send_as(channel, epoch, vec![n; 32], true).await.unwrap();
        // As 0.14 noted it.
        sqlx::query(
            "INSERT INTO keyring_answers (space, message_id, device_key) VALUES (0, $1, $2)",
        )
        .bind(request as i64)
        .bind(vec![n; 32])
        .execute(&server.pool)
        .await
        .unwrap();
    }
    let sampled = async || {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM pg_stats WHERE tablename = 'keyring_answers' AND attname = 'device_key'",
        )
        .fetch_one(&server.pool)
        .await
        .unwrap()
    };
    for sql in [
        "ANALYZE keyring_answers",
        "DELETE FROM keyring_answers",
        "ANALYZE keyring_answers",
    ] {
        sqlx::raw_sql(sql).execute(&server.pool).await.unwrap();
    }
    assert_eq!(sampled().await, 1);
    moose_server::delivery::clear_old_claims(&server.pool)
        .await
        .unwrap();
    assert_eq!(sampled().await, 0);
}

#[tokio::test]
async fn a_claim_is_forgotten_within_seconds_of_its_end() {
    let (server, [(_, mut o), (_, mut a)], channel, epoch) = two_readers().await;
    // What earlier versions wrote there is cleared from the table's file.
    common::kept::until("the claims' table to be vacuumed", || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT vacuum_count FROM pg_stat_user_tables WHERE relname = 'keyring_answers'",
        )
        .fetch_one(&server.pool)
        .await
        .unwrap()
            > 0
    })
    .await;
    let first = a.send_as(channel, epoch, vec![1; 32], true).await.unwrap();
    let second = a.send_as(channel, epoch, vec![2; 32], true).await.unwrap();
    // One of a device that 0.14 noted, about to end.
    sqlx::query(
        "INSERT INTO keyring_answers (space, message_id, device_key, claimed_at)
         VALUES (0, $1, '\\x07', now() - interval '4 minutes 58 seconds')",
    )
    .bind(first as i64)
    .execute(&server.pool)
    .await
    .unwrap();
    o.claim_keyring(channel, second).await.unwrap();
    let started = std::time::Instant::now();
    loop {
        let left: Vec<i64> = sqlx::query_scalar("SELECT message_id FROM keyring_answers")
            .fetch_all(&server.pool)
            .await
            .unwrap();
        if left == [second as i64] {
            break;
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "still there: {left:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

// -- Changes that break a group ---------------------------------------------

/// A channel whose group stands at epoch 1, with the owner and others in it,
/// all connected.
struct Room {
    server: TestServer,
    owner: Person,
    client: Client,
    channel: u64,
    others: Vec<(Person, Client)>,
}

impl Room {
    async fn of(others: usize) -> Self {
        let (server, owner, mut client) = founded().await;
        let (channel, ..) = channel_with_group(&owner, &mut client).await;
        let entry = client.entry(&owner.identity, invite(b"welcome")).await;
        client.submit(entry).await.unwrap();
        let mut room = Self {
            server,
            owner,
            client,
            channel,
            others: vec![],
        };
        for _ in 0..others {
            room.join().await;
        }
        room
    }

    async fn join(&mut self) {
        let who = Person::new();
        let (mut client, _) = Client::login(&self.server, &who).await;
        let entry = client.entry(&who.identity, join(&who, b"welcome")).await;
        client.submit(entry).await.unwrap();
        self.others.push((who, client));
    }
}

/// A change to `channel`'s group at `epoch` that nobody can read.
async fn unreadable_change(client: &mut Client, channel: u64, epoch: u64) -> Result<(), pb::Error> {
    unreadable_change_of(client, channel, 0, epoch).await
}

/// The same to the group that began at `start`, or the first of one that does.
async fn unreadable_change_of(
    client: &mut Client,
    channel: u64,
    start: u64,
    epoch: u64,
) -> Result<(), pb::Error> {
    let mut commit = vec![0, 1, 0, 2, 16];
    commit.extend(moose_core::encryption::group_id(channel, start));
    commit.extend((epoch - start).to_be_bytes());
    commit.extend([3, 0, 0, 0]);
    let head_sequence = client.head().await.sequence;
    let submit = pb::SubmitCommit {
        channel,
        epoch,
        commit,
        head_sequence,
        ..Default::default()
    };
    let answer = client.request(Request::SubmitCommit(submit)).await;
    answer.map(|_| ())
}

#[tokio::test]
async fn a_member_with_a_new_key_has_no_new_allowance_of_changes() {
    let mut room = Room::of(1).await;
    let (channel, mut epoch) = (room.channel, 1);
    let (bob, client) = &mut room.others[0];
    while unreadable_change(client, channel, epoch).await.is_ok() {
        epoch += 1;
    }
    assert!(epoch > moose_server::delivery::COMMITS_AT_ONCE as u64);
    let new = Person {
        recovery: RecoveryKey::parse(&bob.recovery.to_display()).unwrap(),
        ..Person::new()
    };
    let statement = moose_core::identity::sign_rotation(&bob.recovery, bob.id(), new.id(), now());
    let rotation = Change::RotateIdentity(pb::RotateIdentity {
        statement: Some(statement),
        new_document: Some(new.document(1, vec![])),
    });
    let (mut at_new, _) = Client::login(&room.server, &new).await;
    let entry = at_new.entry(&new.identity, rotation).await;
    at_new.submit(entry).await.unwrap();
    let refused = unreadable_change(&mut at_new, channel, epoch).await;
    assert_eq!(refused.unwrap_err().code(), ErrorCode::RateLimited);
    let owner = &mut room.client;
    unreadable_change(owner, channel, epoch).await.unwrap();
}

#[tokio::test]
async fn one_members_changes_to_a_group_are_paced_and_nobody_elses_are() {
    let mut room = Room::of(2).await;
    let (channel, mut epoch) = (room.channel, 1);
    let at_once = moose_server::delivery::COMMITS_AT_ONCE as u64;
    let [(_, bob), (_, carol)] = &mut room.others[..] else {
        panic!("two others");
    };
    // The first follows the members' joins, and isn't counted.
    unreadable_change(carol, channel, epoch).await.unwrap();
    epoch += 1;
    for _ in 0..at_once {
        unreadable_change(bob, channel, epoch).await.unwrap();
        epoch += 1;
    }
    let refused = unreadable_change(bob, channel, epoch).await.unwrap_err();
    assert_eq!(refused.code(), ErrorCode::RateLimited);
    assert!((5_000..=10_000).contains(&refused.wait_ms), "{refused:?}");
    // One that isn't ordered counts for nothing.
    unreadable_change(carol, channel, epoch).await.unwrap();
    let late = unreadable_change(carol, channel, epoch).await.unwrap_err();
    assert_eq!(late.code(), ErrorCode::StaleEpoch);
    epoch += 1;
    // Whoever may remove members has more.
    for _ in 0..at_once + 3 {
        let owner = &mut room.client;
        unreadable_change(owner, channel, epoch).await.unwrap();
        epoch += 1;
    }
    let most = moose_server::delivery::COMMITS_AT_ONCE_MANAGING
        * moose_server::delivery::COMMIT_EVERY_MANAGING;
    sqlx::query(
        "UPDATE commit_pace SET full_at = clock_timestamp() + make_interval(secs => $1)
         WHERE full_at = (SELECT max(full_at) FROM commit_pace WHERE identity = $2)",
    )
    .bind(most)
    .bind(room.owner.id().as_bytes().as_slice())
    .execute(&room.server.pool)
    .await
    .unwrap();
    let owner = &mut room.client;
    let refused = unreadable_change(owner, channel, epoch).await.unwrap_err();
    assert!((1..=5_000).contains(&refused.wait_ms), "{refused:?}");
    let counted: i64 = sqlx::query_scalar("SELECT count(*) FROM commit_pace")
        .fetch_one(&room.server.pool)
        .await
        .unwrap();
    assert_eq!(counted, 3);
    // Ten seconds on there is one more.
    sqlx::query("UPDATE commit_pace SET full_at = full_at - interval '10 seconds'")
        .execute(&room.server.pool)
        .await
        .unwrap();
    let bob = &mut room.others[0].1;
    unreadable_change(bob, channel, epoch).await.unwrap();
    let refused = unreadable_change(bob, channel, epoch + 1)
        .await
        .unwrap_err();
    assert_eq!(refused.code(), ErrorCode::RateLimited);
}

#[tokio::test]
async fn a_new_group_stands_for_seconds_against_who_changed_as_much_and_not_against_others() {
    let mut room = Room::of(2).await;
    let channel = room.channel;
    let [(_, bob), (_, carol)] = &mut room.others[..] else {
        panic!("two others");
    };
    unreadable_change(bob, channel, 1).await.unwrap();
    // Carol's first, which starts a group.
    unreadable_change_of(carol, channel, 2, 2).await.unwrap();
    let answer = unreadable_change_of(bob, channel, 2, 3).await;
    let refused = answer.unwrap_err();
    assert_eq!(refused.code(), ErrorCode::RateLimited);
    assert!((1..=3_000).contains(&refused.wait_ms), "{refused:?}");
    sqlx::query("UPDATE commit_pace SET started_at = started_at - interval '3 seconds'")
        .execute(&room.server.pool)
        .await
        .unwrap();
    let [(_, bob), (_, carol)] = &mut room.others[..] else {
        panic!("two others");
    };
    for epoch in 3..6 {
        unreadable_change_of(bob, channel, 2, epoch).await.unwrap();
    }
    // Who made fewer changes needn't wait for one that Bob starts.
    unreadable_change_of(bob, channel, 6, 6).await.unwrap();
    unreadable_change_of(carol, channel, 6, 7).await.unwrap();
}

/// `who` lists `more` devices that nobody has beside their own.
async fn lists_devices(who: &Person, client: &mut Client, version: u64, more: usize) {
    use moose_core::identity::{issue_device_certificate, next_document};
    let nobodys = |_| {
        let device = SigningKey::generate().public();
        issue_device_certificate(&who.identity, device, "Phone", 1)
    };
    let document = next_document(&who.identity, &who.document(1, vec![]), |content| {
        content.devices.extend((0..more).map(nobodys));
        content.version = version;
    });
    let document = Some(document.unwrap());
    let change = Change::UpdateIdentity(pb::UpdateIdentity { document });
    client.submit_change(&who.identity, change).await;
}

/// Where one person makes them for another's changes to follow.
#[tokio::test]
async fn changes_that_follow_somebody_elses_entries_are_bounded_as_well() {
    let mut room = Room::of(2).await;
    let (channel, mut epoch) = (room.channel, 1);
    let [(bobs, bob), (carol, carols)] = &mut room.others[..] else {
        panic!("two others");
    };
    let started = std::time::Instant::now();
    let refused = loop {
        // A connection has its own allowance of requests, which this many in no
        // time use up before the changes are bounded. Both sign in anew on the
        // way: waiting would let more changes through.
        if epoch % 16 == 0 {
            *bob = Client::login(&room.server, bobs).await.0;
            *carols = Client::login(&room.server, carol).await.0;
        }
        lists_devices(carol, carols, epoch + 1, (epoch % 2) as usize).await;
        match unreadable_change(bob, channel, epoch).await {
            Ok(()) => epoch += 1,
            Err(refused) => break refused,
        }
        assert!(epoch < 60, "no bound");
    };
    assert_eq!(refused.code(), ErrorCode::RateLimited);
    assert!((1..=5_000).contains(&refused.wait_ms), "{refused:?}");
    use moose_server::delivery::{COMMITS_AT_ONCE, FOLLOWING_AT_ONCE};
    let both = (COMMITS_AT_ONCE + FOLLOWING_AT_ONCE) as u64;
    let more = started.elapsed().as_secs() * 3 / 10 + 2;
    assert!((both..=both + more).contains(&(epoch - 1)), "{epoch}");
}

#[tokio::test]
async fn a_new_group_stands_against_changes_that_follow_an_entry_but_its_starters() {
    let mut room = Room::of(2).await;
    let channel = room.channel;
    let [(bobs, bob), (_, carol)] = &mut room.others[..] else {
        panic!("two others");
    };
    // Carol made more changes than Bob, who could end her group at once.
    for epoch in 1..4 {
        unreadable_change(carol, channel, epoch).await.unwrap();
    }
    unreadable_change_of(carol, channel, 4, 4).await.unwrap();
    lists_devices(&room.owner, &mut room.client, 2, 1).await;
    let answer = unreadable_change_of(bob, channel, 4, 5).await;
    let refused = answer.unwrap_err();
    assert_eq!(refused.code(), ErrorCode::RateLimited);
    assert!((1..=3_000).contains(&refused.wait_ms), "{refused:?}");
    lists_devices(bobs, bob, 2, 1).await;
    unreadable_change_of(carol, channel, 4, 5).await.unwrap();
}

#[tokio::test]
async fn what_was_counted_before_the_clock_was_set_back_holds_nobody_up() {
    let mut room = Room::of(2).await;
    let (channel, at_once) = (room.channel, moose_server::delivery::COMMITS_AT_ONCE as u64);
    let [(_, bob), (_, carol)] = &mut room.others[..] else {
        panic!("two others");
    };
    unreadable_change_of(carol, channel, 1, 1).await.unwrap();
    // An hour back: Carol's group began in the future.
    let back = "UPDATE commit_pace SET full_at = full_at + interval '1 hour',
                    following_full_at = following_full_at + interval '1 hour',
                    counted_at = counted_at + interval '1 hour',
                    started_at = started_at + interval '1 hour'";
    sqlx::raw_sql(back)
        .execute(&room.server.pool)
        .await
        .unwrap();
    for epoch in 2..2 + at_once {
        unreadable_change_of(bob, channel, 1, epoch).await.unwrap();
    }
    let answer = unreadable_change_of(bob, channel, 1, 2 + at_once).await;
    assert_eq!(answer.unwrap_err().code(), ErrorCode::RateLimited);
    // By less than a full allowance, too.
    let back = back.replace("1 hour", "20 seconds");
    sqlx::raw_sql(sqlx::AssertSqlSafe(back))
        .execute(&room.server.pool)
        .await
        .unwrap();
    let at = 2 + at_once;
    unreadable_change_of(bob, channel, 1, at).await.unwrap();
}

#[tokio::test]
async fn devices_one_member_lists_do_not_take_a_channel_over_the_line() {
    let mut room = Room::of(3).await;
    let channel = room.channel;
    let (who, client) = &mut room.others[0];
    lists_devices(who, client, 2, 30).await;
    let (who, client) = &mut room.others[1];
    lists_devices(who, client, 2, 30).await;
    // Many people do.
    for _ in 0..moose_server::delivery::PACED_DEVICES - 5 {
        room.join().await;
    }
    let client = &mut room.client;
    for epoch in 1..=2 * moose_server::delivery::COMMITS_AT_ONCE as u64 {
        unreadable_change(client, channel, epoch).await.unwrap();
    }
}

// -- Groups too large to bound every change ----------------------------------

/// More devices than [`moose_server::delivery::PACED_DEVICES`], and nothing
/// for a change to follow: the group stands at epoch 2.
async fn crowd() -> Room {
    let mut room = Room::of(moose_server::delivery::PACED_DEVICES).await;
    unreadable_change(&mut room.client, room.channel, 1)
        .await
        .unwrap();
    room
}

/// Starts a group at `epoch`, for the change at `unreadable_at`.
async fn start_for(
    client: &mut Client,
    channel: u64,
    epoch: u64,
    unreadable_at: Option<u64>,
) -> Result<(), pb::Error> {
    let mut commit = vec![0, 1, 0, 2, 16];
    commit.extend(moose_core::encryption::group_id(channel, epoch));
    commit.extend(0u64.to_be_bytes());
    commit.extend([3, 0, 0, 0]);
    let submit = pb::SubmitCommit {
        channel,
        epoch,
        commit,
        head_sequence: client.head().await.sequence,
        unreadable_at,
        ..Default::default()
    };
    let answer = client.request(Request::SubmitCommit(submit)).await;
    answer.map(|_| ())
}

const HOUR_MS: u32 = 3_600_000;

#[track_caller]
fn waits(answer: Result<(), pb::Error>, within: std::ops::RangeInclusive<u32>) {
    let refused = answer.unwrap_err();
    assert_eq!(refused.code(), ErrorCode::RateLimited);
    assert!(within.contains(&refused.wait_ms), "{refused:?}");
}

#[tokio::test]
async fn in_a_large_group_a_change_others_cant_read_counts_against_both() {
    let mut room = crowd().await;
    let channel = room.channel;
    let (at_once, mut epoch) = (moose_server::delivery::COMPLAINTS_AT_ONCE as u64, 2);
    let [(_, bob), (_, carol), (_, dave), ..] = &mut room.others[..] else {
        panic!("three others");
    };
    let mut start = 0;
    for _ in 0..at_once {
        unreadable_change_of(bob, channel, start, epoch)
            .await
            .unwrap();
        start_for(carol, channel, epoch + 1, Some(epoch))
            .await
            .unwrap();
        (start, epoch) = (epoch + 1, epoch + 2);
    }
    let hour = HOUR_MS - 60_000..=HOUR_MS;
    waits(
        unreadable_change_of(bob, channel, start, epoch).await,
        hour.clone(),
    );
    waits(
        start_for(carol, channel, epoch, Some(epoch - 1)).await,
        hour.clone(),
    );
    // Each has the other left.
    unreadable_change_of(carol, channel, start, epoch)
        .await
        .unwrap();
    start_for(bob, channel, epoch + 1, None).await.unwrap();
    (start, epoch) = (epoch + 1, epoch + 2);

    // Who was removed isn't kept in: one more that follows an entry goes.
    lists_devices(&room.owner, &mut room.client, 2, 1).await;
    unreadable_change_of(bob, channel, start, epoch)
        .await
        .unwrap();
    start_for(dave, channel, epoch + 1, Some(epoch))
        .await
        .unwrap();
    // Nobody complains of one twice, but at their own cost.
    start_for(dave, channel, epoch + 2, Some(epoch))
        .await
        .unwrap();
    (start, epoch) = (epoch + 2, epoch + 3);
    lists_devices(&room.owner, &mut room.client, 3, 0).await;
    let late = unreadable_change_of(bob, channel, start, epoch).await;
    waits(late, 30_000..=40_000);
    // Then only if nobody else does.
    sqlx::query("UPDATE governance_log SET appended_at = appended_at - interval '40 seconds'")
        .execute(&room.server.pool)
        .await
        .unwrap();
    unreadable_change_of(bob, channel, start, epoch)
        .await
        .unwrap();
    // An hour on there is one more of each.
    sqlx::query(
        "UPDATE commit_pace SET faults_full_at = faults_full_at - interval '2 hours',
             complaints_full_at = complaints_full_at - interval '1 hour'",
    )
    .execute(&room.server.pool)
    .await
    .unwrap();
    unreadable_change_of(bob, channel, start, epoch + 1)
        .await
        .unwrap();
    start_for(carol, channel, epoch + 2, Some(epoch + 1))
        .await
        .unwrap();
}

#[tokio::test]
async fn whoever_starts_a_large_group_again_is_left_alone_meanwhile() {
    let mut room = crowd().await;
    let channel = room.channel;
    let claim = async |client: &mut Client, restart_at: u64| {
        let claim = pb::ClaimCommit {
            group: channel,
            head_sequence: client.head().await.sequence,
            restart_at,
        };
        match client.request(Request::ClaimCommit(claim)).await.unwrap() {
            Reply::CommitLease(lease) => !lease.other,
            other => panic!("{other:?}"),
        }
    };
    let complaints = async |who: &Person| -> i64 {
        sqlx::query_scalar(
            "SELECT coalesce(round(extract(epoch FROM max(complaints_full_at) - now()) / 3600), 0)::bigint
             FROM commit_pace WHERE identity = $1",
        )
        .bind(who.id().as_bytes().as_slice())
        .fetch_one(&room.server.pool)
        .await
        .unwrap()
    };
    let [(bobs, bob), (carols, carol), (daves, dave), ..] = &mut room.others[..] else {
        panic!("three others");
    };
    unreadable_change(bob, channel, 2).await.unwrap();
    assert!(claim(carol, 3).await);
    assert!(claim(carol, 3).await);
    assert!(!claim(dave, 3).await);
    assert_eq!((complaints(carols).await, complaints(daves).await), (1, 0));
    waits(unreadable_change(dave, channel, 3).await, 1..=16_000);
    // Paid by the claim.
    start_for(carol, channel, 3, Some(2)).await.unwrap();
    assert_eq!(complaints(carols).await, 1);
    unreadable_change_of(dave, channel, 3, 4).await.unwrap();

    // One whose claim another's start makes useless has it back.
    assert!(claim(carol, 5).await);
    assert_eq!(complaints(carols).await, 2);
    start_for(dave, channel, 5, None).await.unwrap();
    assert_eq!((complaints(carols).await, complaints(daves).await), (1, 1));

    // A change that takes somebody out waits for no start, at a cost.
    assert!(claim(carol, 6).await);
    lists_devices(bobs, bob, 2, 1).await;
    lists_devices(bobs, bob, 3, 0).await;
    unreadable_change_of(dave, channel, 5, 6).await.unwrap();
    let faults: i64 = sqlx::query_scalar(
        "SELECT round(extract(epoch FROM faults_full_at - now()) / 3600)::bigint
         FROM commit_pace WHERE identity = $1",
    )
    .bind(daves.id().as_bytes().as_slice())
    .fetch_one(&room.server.pool)
    .await
    .unwrap();
    assert_eq!(faults, 1);

    // Without complaints left there is none to claim.
    for epoch in [7, 8] {
        start_for(dave, channel, epoch, None).await.unwrap();
    }
    assert!(!claim(dave, 9).await);
    assert!(claim(carol, 9).await);

    // One that nobody follows for a minute ends no claim either, but at the same
    // cost; it goes once that is over, whatever is counted.
    lists_devices(bobs, bob, 4, 1).await;
    for sql in [
        "UPDATE commit_pace SET faults_full_at = now() + interval '4 hours'",
        "UPDATE governance_log SET appended_at = appended_at - interval '60 seconds'",
    ] {
        sqlx::query(sql).execute(&room.server.pool).await.unwrap();
    }
    let early = unreadable_change_of(dave, channel, 8, 9).await;
    waits(early, 1..=16_000);
    sqlx::query("UPDATE commit_leases SET expires_at = expires_at - 30")
        .execute(&room.server.pool)
        .await
        .unwrap();
    unreadable_change_of(dave, channel, 8, 9).await.unwrap();
}

#[tokio::test]
async fn a_device_asking_to_be_added_anew_says_for_which_change() {
    let mut room = crowd().await;
    let channel = room.channel;
    let [(bobs, bob), (_, carol), ..] = &mut room.others[..] else {
        panic!("two others");
    };
    unreadable_change(bob, channel, 2).await.unwrap();
    for _ in 0..2 {
        let ask = pb::AddAnew {
            group: channel,
            unreadable_at: Some(2),
        };
        carol.request(Request::AddAnew(ask)).await.unwrap();
    }
    let counted: Vec<(Vec<u8>, i64, i64)> = sqlx::query_as(
        "SELECT identity, coalesce(round(extract(epoch FROM faults_full_at - now()) / 3600), 0)::bigint,
                coalesce(round(extract(epoch FROM complaints_full_at - now()) / 3600), 0)::bigint
         FROM commit_pace
         WHERE greatest(faults_full_at, complaints_full_at) > now() + interval '1 minute' ORDER BY 2",
    )
    .fetch_all(&room.server.pool)
    .await
    .unwrap();
    let [(_, 0, 1), (sender, 1, 0)] = &counted[..] else {
        panic!("{counted:?}");
    };
    assert_eq!(*sender, bobs.id().to_vec());

    // Nobody added them: the group they start for it costs nothing more, once.
    for (epoch, complaints) in [(3, 1), (4, 2)] {
        start_for(carol, channel, epoch, Some(2)).await.unwrap();
        let counted: i64 = sqlx::query_scalar(
            "SELECT max(round(extract(epoch FROM complaints_full_at - now()) / 3600))::bigint
             FROM commit_pace",
        )
        .fetch_one(&room.server.pool)
        .await
        .unwrap();
        assert_eq!(counted, complaints);
    }
}

/// So many complaints, and faults, stand against `who`.
async fn stands_against(pool: &PgPool, who: &Person) -> (i64, i64) {
    let counted: Option<(i64, i64)> = sqlx::query_as(
        "SELECT coalesce(round(extract(epoch FROM complaints_full_at - now()) / 3600), 0)::bigint,
                coalesce(round(extract(epoch FROM faults_full_at - now()) / 3600), 0)::bigint
         FROM commit_pace WHERE identity = $1",
    )
    .bind(who.id().as_bytes().as_slice())
    .fetch_optional(pool)
    .await
    .unwrap();
    counted.unwrap_or_default()
}

/// Each change somebody names costs them as much as whoever sent it.
#[tokio::test]
async fn nobody_has_more_counted_against_others_than_against_themselves() {
    let mut room = crowd().await;
    let (channel, pool) = (room.channel, room.server.pool.clone());
    let [
        (bobs, bob),
        (carols, carol),
        (daves, dave),
        (erins, erin),
        ..,
    ] = &mut room.others[..]
    else {
        panic!("four others");
    };
    for epoch in 2..7 {
        let who = if epoch < 4 { &mut *bob } else { &mut *dave };
        unreadable_change(who, channel, epoch).await.unwrap();
    }
    let ask = async |who: &mut Client, at: u64| {
        let ask = pb::AddAnew {
            group: channel,
            unreadable_at: Some(at),
        };
        who.request(Request::AddAnew(ask)).await.unwrap();
    };
    for (at, own, bobs_faults, daves_faults) in
        [(2, 1, 1, 0), (2, 1, 1, 0), (3, 2, 2, 0), (4, 3, 2, 1)]
    {
        ask(carol, at).await;
        assert_eq!(stands_against(&pool, carols).await, (own, 0), "{at}");
        assert_eq!(stands_against(&pool, bobs).await, (0, bobs_faults), "{at}");
        assert_eq!(
            stands_against(&pool, daves).await,
            (0, daves_faults),
            "{at}"
        );
    }
    // Past their own they name nobody, nor by the group they may start for an
    // earlier one, once.
    start_for(carol, channel, 7, Some(5)).await.unwrap();
    assert_eq!(stands_against(&pool, carols).await, (3, 0));
    assert_eq!(stands_against(&pool, daves).await, (0, 1));
    waits(
        start_for(carol, channel, 8, Some(5)).await,
        HOUR_MS - 60_000..=HOUR_MS,
    );
    // Nor by a claim that such a one paid for; one that counts names one.
    let claim = async |who: &mut Client, restart_at: u64| {
        let claim = pb::ClaimCommit {
            group: channel,
            head_sequence: who.head().await.sequence,
            restart_at,
        };
        match who.request(Request::ClaimCommit(claim)).await.unwrap() {
            Reply::CommitLease(lease) => assert!(!lease.other),
            other => panic!("{other:?}"),
        }
    };
    unreadable_change_of(bob, channel, 7, 8).await.unwrap();
    unreadable_change_of(dave, channel, 7, 9).await.unwrap();
    ask(erin, 8).await;
    claim(erin, 10).await;
    start_for(erin, channel, 10, Some(9)).await.unwrap();
    assert_eq!(stands_against(&pool, erins).await, (1, 0));
    assert_eq!(stands_against(&pool, daves).await, (0, 1));
    claim(erin, 11).await;
    start_for(erin, channel, 11, Some(9)).await.unwrap();
    assert_eq!(stands_against(&pool, erins).await, (2, 0));
    assert_eq!(stands_against(&pool, daves).await, (0, 2));
}

/// A name or a topic changes nobody's encryption, so nobody's change is owed
/// to it.
#[tokio::test]
async fn only_an_entry_that_changed_who_reads_a_channel_waits_to_be_followed() {
    let mut room = crowd().await;
    let (channel, pool) = (room.channel, room.server.pool.clone());
    let [(_, bob), (_, carol), ..] = &mut room.others[..] else {
        panic!("two others");
    };
    let faults = "UPDATE commit_pace SET faults_full_at = now() + interval '4 hours'";
    let later = "UPDATE governance_log SET appended_at = appended_at - interval '55 seconds'";
    unreadable_change(bob, channel, 2).await.unwrap();
    start_for(carol, channel, 3, Some(2)).await.unwrap();
    let topic = Change::EditChannel(pb::EditChannel {
        channel,
        topic: Some("News".into()),
        ..Default::default()
    });
    room.client.submit_change(&room.owner.identity, topic).await;
    for sql in [faults, later] {
        sqlx::query(sql).execute(&pool).await.unwrap();
    }
    waits(
        unreadable_change_of(bob, channel, 3, 4).await,
        HOUR_MS..=3 * HOUR_MS,
    );
    // Somebody is let in long after it: that is what waits, for 60 s from
    // then on, and it took nobody out.
    lists_devices(&room.owner, &mut room.client, 2, 1).await;
    waits(
        unreadable_change_of(bob, channel, 3, 4).await,
        55_000..=60_000,
    );
    // One less since: for 40 s.
    sqlx::query(later).execute(&pool).await.unwrap();
    lists_devices(&room.owner, &mut room.client, 3, 0).await;
    waits(
        unreadable_change_of(bob, channel, 3, 4).await,
        35_000..=40_000,
    );
    sqlx::query(later).execute(&pool).await.unwrap();
    unreadable_change_of(bob, channel, 3, 4).await.unwrap();
}

#[tokio::test]
async fn key_packages_of_many_devices_are_claimed_at_once_within_the_same_limits() {
    let mut room = Room::of(2).await;
    let of = |person: &Person| person.device.public().to_vec();
    let [(bobs, bob), (carols, carol)] = &mut room.others[..] else {
        panic!("two others");
    };
    let (once, last) = (once_packages(bobs, 6), last_resort(bobs));
    bob.publish_with_last_resort(once.clone(), last.clone())
        .await
        .unwrap();
    let nobody = SigningKey::generate().public().to_vec();
    let ask = vec![of(carols), of(bobs), nobody];
    let claim = async |client: &mut Client, device_keys: Vec<Vec<u8>>| {
        let claim = Request::ClaimKeyPackages(pb::ClaimKeyPackages { device_keys });
        client.request(claim).await.map(|r| match r {
            Reply::KeyPackages(p) => p.packages,
            other => panic!("{other:?}"),
        })
    };
    let most = moose_server::delivery::ONE_TIME_CLAIMS_PER_CLAIMER as usize;
    let kept = once[..most].iter().chain([&last, &last]);
    for (n, package) in kept.enumerate() {
        let given = claim(carol, ask.clone()).await.unwrap();
        assert_eq!(given, [vec![], package.clone(), vec![]], "{n}");
    }
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM key_packages WHERE NOT last_resort")
        .fetch_one(&room.server.pool)
        .await
        .unwrap();
    assert_eq!(left, 2);
    let noted: i64 = sqlx::query_scalar("SELECT count(*) FROM claimed_key_packages")
        .fetch_one(&room.server.pool)
        .await
        .unwrap();
    assert_eq!(noted, most as i64 + 1);

    use moose_server::delivery::{CLAIMS_AT_ONCE, CLAIMS_IN_ONE};
    for wrong in [vec![], vec![vec![1; 32]; CLAIMS_IN_ONE + 1], vec![vec![1]]] {
        let refused = claim(carol, wrong).await.unwrap_err();
        assert_eq!(refused.code(), ErrorCode::Malformed);
    }
    let full = vec![of(bobs); CLAIMS_IN_ONE];
    for _ in 0..CLAIMS_AT_ONCE as usize / CLAIMS_IN_ONE - 1 {
        claim(carol, full.clone()).await.unwrap();
    }
    // A slow machine takes so long for those that there are more by now.
    let mut refused = false;
    for _ in 0..3 {
        refused |= claim(carol, full.clone()).await.is_err();
    }
    assert!(refused);
    // Each has a limit of their own.
    claim(bob, full).await.unwrap();
}

fn once_packages(person: &Person, count: usize) -> Vec<Vec<u8>> {
    let device = device(person);
    (0..count).map(|_| device.key_package().unwrap()).collect()
}

fn last_resort(person: &Person) -> Vec<u8> {
    device(person).last_resort_key_package().unwrap()
}

/// Whose device sent a change is told to all who may read there, since it may
/// break the group for some of them only, and kept for a week.
#[tokio::test]
async fn who_sent_a_change_is_told_to_everybody_in_the_channel() {
    let mut room = Room::of(2).await;
    let channel = room.channel;
    let bobs = room.others[0].0.id().to_vec();
    let told = async |client: &mut Client| {
        let ask = pb::GetCommits {
            channel,
            ..Default::default()
        };
        match client.request(Request::GetCommits(ask)).await.unwrap() {
            Reply::Commits(page) => (page.commits.last().unwrap()).sent_by.clone(),
            other => panic!("{other:?}"),
        }
    };
    unreadable_change(&mut room.others[0].1, channel, 1)
        .await
        .unwrap();
    assert_eq!(told(&mut room.client).await, bobs);
    for (_, client) in &mut room.others {
        assert_eq!(told(client).await, bobs);
    }
    // A server of before stored none.
    sqlx::query("DELETE FROM commit_senders")
        .execute(&room.server.pool)
        .await
        .unwrap();
    assert_eq!(told(&mut room.client).await, [0; 0]);
}

// -- Tokens of an account that ended ----------------------------------------

#[tokio::test]
async fn who_manages_the_community_is_asked_to_end_the_tokens_of_a_suspended_member() {
    let mut room = Room::of(1).await;
    let (channel, epoch) = (room.channel, 1);
    make_home_account(&room.server, &room.others[0].0, "eve").await;
    let (answer, tokens) = fetch_tokens(&mut room.others[0].1, &[(Class::Send, channel, 2)]).await;
    let asked = async |client: &mut Client, within| {
        let ask =
            client.event_where(|e| matches!(e, pb::event::Event::RenewRights(_)).then_some(()));
        let within = std::time::Duration::from_millis(within);
        tokio::time::timeout(within, ask).await.is_ok()
    };
    // Somebody who isn't here has no tokens to end.
    make_strangers_account(&room.server, &Person::new(), "mallory").await;
    moose_server::operator::suspend(&room.server.pool, "mallory")
        .await
        .unwrap();
    assert!(!asked(&mut room.client, 1_500).await);
    moose_server::operator::suspend(&room.server.pool, "eve")
        .await
        .unwrap();
    assert!(asked(&mut room.client, 20_000).await);
    let pays = async |n: usize| {
        let token = (&answer, &tokens[0][n]);
        pays_next_hour(&room.server, channel, epoch, token, 10).await
    };
    assert!(pays(0).await, "theirs count until the entry");
    room.client
        .submit_change(
            &room.owner.identity,
            Change::SetCommunity(pb::SetCommunity::default()),
        )
        .await;
    assert!(!pays(1).await);
    // That ended them, so nobody is asked again.
    make_strangers_account(&room.server, &Person::new(), "trent").await;
    moose_server::operator::suspend(&room.server.pool, "trent")
        .await
        .unwrap();
    assert!(!asked(&mut room.client, 1_500).await);
    // Nor are members who manage nothing, ever.
    let mut more = Room::of(2).await;
    make_home_account(&more.server, &more.others[0].0, "eve").await;
    moose_server::operator::suspend(&more.server.pool, "eve")
        .await
        .unwrap();
    assert!(asked(&mut more.client, 20_000).await);
    assert!(!asked(&mut more.others[1].1, 1_000).await);
}

/// Whether an app is asked to end tokens, which is looked into as an account
/// is suspended, whosever it is.
async fn asked_as_a_stranger_is_suspended(room: &mut Room, name: &str) -> bool {
    make_strangers_account(&room.server, &Person::new(), name).await;
    moose_server::operator::suspend(&room.server.pool, name)
        .await
        .unwrap();
    let ask = room
        .client
        .event_where(|e| matches!(e, pb::event::Event::RenewRights(_)).then_some(()));
    let within = std::time::Duration::from_millis(1_500);
    tokio::time::timeout(within, ask).await.is_ok()
}

#[tokio::test]
async fn devices_a_member_goes_on_removing_leave_room_to_end_a_suspended_members_tokens() {
    use moose_core::identity::{
        DocumentContent, MAX_REVOKED, issue_device_certificate, revoke_device, sign_document,
    };
    let mut room = Room::of(2).await;
    make_home_account(&room.server, &room.others[1].0, "eve").await;
    let end = || Change::SetCommunity(pb::SetCommunity::default());
    let lost: Vec<_> = (0..4).map(|_| SigningKey::generate().public()).collect();
    let (who, client) = &mut room.others[0];
    let listed = lost.iter().copied().chain([who.device.public()]);
    let removed = (0..MAX_REVOKED).map(|_| SigningKey::generate().public());
    let mut document = DocumentContent {
        recovery: who.recovery.public(),
        address: moose_core::address::Address::parse("someone@home.example").unwrap(),
        display_name: "Someone".into(),
        devices: listed
            .map(|d| issue_device_certificate(&who.identity, d, "Laptop", 1))
            .collect(),
        revoked: removed.collect(),
        version: 2,
    };
    let sign = |document: &DocumentContent| sign_document(&who.identity, document);
    let mut documents = vec![sign(&document)];
    // Only their name is another: nobody lost anything.
    document.version += 1;
    document.display_name = "Someone else".into();
    documents.push(sign(&document));
    for device in &lost {
        revoke_device(&mut document, device);
        document.version += 1;
        documents.push(sign(&document));
    }
    let mut documents = documents
        .into_iter()
        .map(|d| Change::UpdateIdentity(pb::UpdateIdentity { document: Some(d) }));
    client
        .submit_change(&who.identity, documents.next().unwrap())
        .await;
    client
        .submit_change(&who.identity, documents.next().unwrap())
        .await;
    assert!(!asked_as_a_stranger_is_suspended(&mut room, "a").await);
    for (n, name) in ["b", "c", "d"].into_iter().enumerate() {
        let (who, client) = &mut room.others[0];
        client
            .submit_change(&who.identity, documents.next().unwrap())
            .await;
        let asked = asked_as_a_stranger_is_suspended(&mut room, name).await;
        assert_eq!(asked, n < 2, "{n}");
        if asked {
            room.client.submit_change(&room.owner.identity, end()).await;
        }
    }
    // However many devices went.
    moose_server::operator::suspend(&room.server.pool, "eve")
        .await
        .unwrap();
    let ask = room
        .client
        .event_where(|e| matches!(e, pb::event::Event::RenewRights(_)).then_some(()));
    let within = std::time::Duration::from_secs(20);
    tokio::time::timeout(within, ask).await.unwrap();
}

/// Committing a message takes a second from now on.
async fn commit_slowly(pool: &PgPool) {
    sqlx::raw_sql(
        "CREATE FUNCTION slowly() RETURNS trigger LANGUAGE plpgsql AS
         $$ BEGIN PERFORM pg_sleep(1); RETURN NULL; END $$;
         CREATE CONSTRAINT TRIGGER slowly AFTER INSERT ON messages
         DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION slowly()",
    )
    .execute(pool)
    .await
    .unwrap();
}

/// The next message `client` is told of, within 20 seconds.
async fn told_of(client: &mut Client) -> pb::StoredMessage {
    let told = client.event_where(|e| match e {
        pb::event::Event::Message(m) => Some(m),
        _ => None,
    });
    let told = tokio::time::timeout(std::time::Duration::from_secs(20), told).await;
    told.expect("told of the message")
}

/// A phone that loses its network as its message is being stored: sent again,
/// it is taken for told, so the first try has to tell everyone.
#[tokio::test]
async fn a_message_whose_sender_hangs_up_while_it_is_stored_still_reaches_everyone() {
    use tokio::io::AsyncWriteExt as _;
    let (server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let (answer, tokens) = fetch_tokens(&mut client, &[(Class::Send, channel, 2)]).await;
    commit_slowly(&server.pool).await;
    let paid = payment(&answer, &tokens[0][..1]);
    let request = sealed_text(channel, group.epoch(), vec![7; 64], vec![1; 16], paid);
    let frame = pb::ClientFrame {
        request_id: 5,
        space: 0,
        request: Some(request),
    };
    let body = frame.encode_to_vec();
    let mut sender = tokio::net::TcpStream::connect(server.addr).await.unwrap();
    let head = format!(
        "POST /v1/sealed HTTP/1.1\r\nhost: x\r\ncontent-length: {}\r\n\r\n",
        body.len()
    );
    sender.write_all(head.as_bytes()).await.unwrap();
    sender.write_all(&body).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    drop(sender);
    assert_eq!(told_of(&mut client).await.envelope, vec![7; 64]);
}

/// Stored, but the database's answer never came: whoever sends it again is
/// told that it is there, so everyone else has to be told by then.
#[tokio::test]
async fn a_message_stored_without_the_databases_answer_reaches_everyone_once() {
    for (lost, unanswered) in ways().await {
        let (_server, owner, mut client) = founded_on(unanswered.pool.clone()).await;
        let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
        unanswered.lose_next();
        let mut sent = client
            .send_with_id(channel, group.epoch(), vec![9; 64], vec![3; 16])
            .await;
        // As apps do.
        while sent.is_err() {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            sent = client
                .send_with_id(channel, group.epoch(), vec![9; 64], vec![3; 16])
                .await;
        }
        let id = sent.unwrap().id;
        assert_eq!(told_of(&mut client).await.id, id, "{lost:?}");
        tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
        client.head().await;
        let again = client
            .events
            .iter()
            .filter(|e| matches!(&e.event, Some(pb::event::Event::Message(_))));
        assert_eq!(again.count(), 0, "told once: {lost:?}");
    }
}

/// Nor does it wait for its sender, who may never try again.
#[tokio::test]
async fn a_message_whose_commit_is_read_late_reaches_everyone_though_nobody_sends_it_again() {
    for (_, unanswered) in ways().await {
        let (_server, owner, mut client) = founded_on(unanswered.pool.clone()).await;
        let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
        unanswered.lose_next();
        let _ = client
            .send_with_id(channel, group.epoch(), vec![9; 64], vec![3; 16])
            .await;
        assert_eq!(told_of(&mut client).await.envelope, vec![9; 64]);
    }
}

/// The same for a change to a channel's encryption.
#[tokio::test]
async fn a_commit_stored_without_the_databases_answer_is_told_to_the_channels_readers() {
    for (lost, unanswered) in ways().await {
        let (_server, owner, mut client) = founded_on(unanswered.pool.clone()).await;
        let (channel, me, mut group, _) = channel_with_group(&owner, &mut client).await;
        let entries = client.entries().await.unwrap();
        let readers = readers_at(&entries, channel, channel);
        let commit = spare_commit(&me, &mut group, &readers);
        let epoch = group.epoch();
        unanswered.lose_next();
        let _ = client
            .commit(pb::SubmitCommit {
                channel,
                epoch,
                commit,
                head_sequence: channel,
                ..Default::default()
            })
            .await;
        let ordered = |e| match e {
            pb::event::Event::Commit(c) if c.epoch == epoch => Some(()),
            _ => None,
        };
        told(&mut client, ordered, &format!("the commit: {lost:?}")).await;
    }
}

/// And for a change to the community: with one process nothing else would
/// have it taken in, and whoever it removes would go on being let in.
#[tokio::test]
async fn an_entry_stored_without_the_databases_answer_is_taken_in_and_told() {
    for (lost, unanswered) in ways().await {
        let (_server, owner, mut client) = founded_on(unanswered.pool.clone()).await;
        let entry = client.entry(&owner.identity, invite(b"late")).await;
        let hash = entry_hash(&entry);
        unanswered.lose_next();
        let _ = client.submit(entry).await;
        let appended = |e| match e {
            pb::event::Event::EntryAppended(s) if entry_hash(&s) == hash => Some(()),
            _ => None,
        };
        told(&mut client, appended, &format!("the entry: {lost:?}")).await;
        assert_eq!(client.head().await.hash, hash.to_vec());
    }
}

// -- A community under another number ---------------------------------------

/// What came of each request, by what it asked for.
type Outcomes = Vec<(&'static str, String)>;

/// The kind of answer, or why it was refused.
fn outcome(answer: &Result<Reply, pb::Error>) -> String {
    match answer {
        Ok(reply) => {
            let said = format!("{reply:?}");
            said.split('(').next().unwrap().to_owned()
        }
        Err(e) => format!("refused: {:?}", code(e)),
    }
}

/// Every kind of request at a community, by its owner, a member, someone
/// banned and nobody known. `elsewhere`: it lives under that number, as
/// after it came here from another server.
async fn every_request(elsewhere: Option<u64>) -> Outcomes {
    let (config, pool) = (|c: &mut Config| c.bots = true, fresh_database().await);
    let server = TestServer::start_configured(pool.clone(), config).await;
    let (owner, member, banned) = (Person::new(), Person::new(), Person::new());
    let (mut client, _) = Client::login(&server, &owner).await;
    let token = server.claim_token.clone().unwrap();
    let founding = found(&owner);
    client.submit_with_token(founding, &token).await.unwrap();
    drop(client);
    server.stop().await;
    let space = elsewhere.unwrap_or(0);
    if elsewhere.is_some() {
        sqlx::query("INSERT INTO spaces (id, creator, kind) VALUES ($1, $2, 0)")
            .bind(space as i64)
            .bind(owner.identity.public().to_vec())
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE governance_log SET space = $1")
            .bind(space as i64)
            .execute(&pool)
            .await
            .unwrap();
    }
    let server = TestServer::start_configured(pool, config).await;
    let mut there = Vec::new();
    for person in [&owner, &member, &banned] {
        let (mut client, _) = Client::login(&server, person).await;
        if elsewhere.is_some() {
            client.open_space(space).await.unwrap();
            client.space = space;
        }
        there.push(client);
    }
    let [mut o, mut m, mut b] = <[Client; 3]>::try_from(there).ok().unwrap();
    let (channel, me, mut group, _) = channel_with_group(&owner, &mut o).await;
    let entry = o.entry(&owner.identity, invite(b"in")).await;
    o.submit(entry).await.unwrap();
    for (person, client) in [(&member, &mut m), (&banned, &mut b)] {
        let entry = client.entry(&person.identity, join(person, b"in")).await;
        client.submit(entry).await.unwrap();
    }
    let ban = Change::Ban(pb::Ban {
        member: banned.id().to_vec(),
        ..Default::default()
    });
    let entry = o.entry(&owner.identity, ban).await;
    o.submit(entry).await.unwrap();
    let hook = Change::CreateWebhook(pb::CreateWebhook {
        channel,
        name: "CI".into(),
        token_hash: Sha256::digest(b"token").to_vec(),
        relay_bot: vec![],
    });
    let entry = o.entry(&owner.identity, hook).await;
    let hook = o.submit(entry).await.unwrap().sequence;
    let entries = o.entries().await.unwrap();
    let head = entries.len() as u64 - 1;
    let readers = readers_at(&entries, channel, head);
    let commit = spare_commit(&me, &mut group, &readers);
    let mut out = Outcomes::new();

    let text = |epoch: u64| pb::SendMessage {
        channel,
        epoch,
        envelope: vec![7; 64],
        send_id: moose_server::random_bytes::<16>().to_vec(),
        ..Default::default()
    };
    // A change of the group first: the rest is sent at its epoch.
    let submitted = o
        .request(Request::SubmitCommit(pb::SubmitCommit {
            channel,
            epoch: group.epoch(),
            commit,
            head_sequence: head,
            ..Default::default()
        }))
        .await;
    out.push(("SubmitCommit", outcome(&submitted)));
    let Ok(Reply::CommitAccepted(taken)) = submitted else {
        panic!("{submitted:?}");
    };
    let epoch = taken.epoch;
    let sent = |answer: &Result<Reply, pb::Error>| match answer {
        Ok(Reply::MessageAccepted(m)) => m.id,
        _ => 0,
    };
    let root = o.request(Request::SendMessage(text(epoch))).await;
    out.push(("SendMessage", outcome(&root)));
    let root = sent(&root);
    let wake = wake_everyone();
    let sends = [
        (
            "a reply",
            pb::SendMessage {
                thread: root,
                ..text(epoch)
            },
        ),
        (
            "a pin list",
            pb::SendMessage {
                pins: true,
                ..text(epoch)
            },
        ),
        (
            "a control message",
            pb::SendMessage {
                control: true,
                ..text(epoch)
            },
        ),
        (
            "a mention",
            pb::SendMessage {
                wake: Some(wake),
                ..text(epoch)
            },
        ),
        (
            "a message that disappears",
            pb::SendMessage {
                disappears_after: Some(86_400),
                ..text(epoch)
            },
        ),
    ];
    for (what, message) in sends {
        let request = Request::SendMessage(message);
        out.push((what, outcome(&o.request(request).await)));
    }
    let listed = |request| {
        Request::GetHistory(pb::GetHistory {
            channel,
            limit: 50,
            ..request
        })
    };
    for (what, request) in [
        (
            "the thread",
            pb::GetHistory {
                thread: root,
                ..Default::default()
            },
        ),
        (
            "the pin lists",
            pb::GetHistory {
                pins: true,
                ..Default::default()
            },
        ),
        ("the channel", pb::GetHistory::default()),
    ] {
        let Ok(Reply::Messages(page)) = o.request(listed(request)).await else {
            panic!("no page of {what}");
        };
        let replies: u64 = page.messages.iter().map(|m| u64::from(m.replies)).sum();
        out.push((
            what,
            format!("{} and {replies} replies", page.messages.len()),
        ));
    }

    // With a file, and sealed.
    let file = File::of(b"file");
    let blob = uploaded(&server, &mut o, channel, &file).await;
    let with_file = pb::SendMessage {
        attachments: vec![blob],
        ..text(epoch)
    };
    let with_file = o.request(Request::SendMessage(with_file)).await;
    out.push(("a file", outcome(&with_file)));
    let wanted = [
        (Class::Send, channel, 2),
        (Class::SendFiles, channel, 1),
        (Class::Control, channel, 1),
        (Class::Mention, 0, 1),
        (Class::MentionAll, channel, 1),
    ];
    let (answer, tokens) = fetch_tokens(&mut o, &wanted).await;
    for (of, (class, ..)) in tokens.iter().zip(wanted) {
        assert!(!of.is_empty(), "no token of {class:?} in {elsewhere:?}");
    }
    let paid = |tokens: &[Token]| Some(payment(&answer, tokens));
    let message = pb::SendMessage {
        payment: paid(&tokens[0][..1]),
        ..text(epoch)
    };
    let sealed_text = sealed_in(&server, space, Request::SendMessage(message.clone())).await;
    out.push(("a sealed message", outcome(&sealed_text)));
    let again = pb::SendMessage {
        send_id: vec![9; 16],
        ..message
    };
    let again = sealed_in(&server, space, Request::SendMessage(again)).await;
    out.push(("a token spent twice", outcome(&again)));
    if elsewhere.is_some() {
        // Those of one community are worth nothing in another.
        let other = pb::SendMessage {
            payment: paid(&tokens[0][1..]),
            ..text(epoch)
        };
        let other = sealed_in(&server, 0, Request::SendMessage(other)).await;
        assert!(other.is_err());
    }
    let mention = pb::SendMessage {
        payment: paid(&tokens[0][1..]),
        mention_payment: paid(&tokens[4]),
        wake: Some(wake_everyone()),
        ..text(epoch)
    };
    let mention = sealed_in(&server, space, Request::SendMessage(mention)).await;
    out.push(("a sealed mention", outcome(&mention)));

    // A webhook's post, from outside to the channel; an app asks for those
    // that wait as it opens a community.
    let ask = || Request::GetWebhookPosts(pb::GetWebhookPosts {});
    o.request(ask()).await.unwrap();
    use base64::Engine as _;
    let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b"token");
    let posted = reqwest::Client::new()
        .post(format!("http://{}/v1/hooks/{hook}/{token}", server.addr))
        .body(r#"{"content":"built"}"#)
        .send()
        .await
        .unwrap();
    out.push(("a webhook's post", posted.status().to_string()));
    let waits = |e| matches!(e, pb::event::Event::WebhookPostsWaiting(_)).then_some(());
    told(&mut o, waits, "a post that waits").await;
    let Ok(Reply::WebhookPosts(posts)) = o
        .request(Request::GetWebhookPosts(pb::GetWebhookPosts {}))
        .await
    else {
        panic!("no posts");
    };
    out.push(("GetWebhookPosts", posts.posts.len().to_string()));
    let relayed = pb::SendMessage {
        webhook_post: posts.posts.first().map_or(0, |p| p.id),
        ..text(epoch)
    };
    let relayed = o.request(Request::SendMessage(relayed)).await;
    out.push(("a post relayed", outcome(&relayed)));

    // Changes to it.
    let state = Community::replay(&o.entries().await.unwrap()).unwrap();
    let attestation = sign_attestation(&owner.identity, &state, now());
    let attest = Request::Attest(pb::Attest {
        attestation: Some(attestation),
    });
    out.push(("Attest", outcome(&o.request(attest).await)));
    let changes = [
        (
            "a channel made",
            Change::CreateChannel(pb::CreateChannel {
                name: "forum".into(),
                forum: true,
                ..Default::default()
            }),
        ),
        (
            "a message deleted",
            Change::DeleteMessage(pb::DeleteMessage {
                channel,
                message_id: root.to_be_bytes().to_vec(),
            }),
        ),
        (
            "a webhook ended",
            Change::DeleteWebhook(pb::DeleteWebhook { webhook: hook }),
        ),
    ];
    for (what, change) in changes {
        let entry = o.entry(&owner.identity, change).await;
        let taken = o.submit(entry).await.map(Reply::EntryAccepted);
        out.push((what, outcome(&taken)));
    }

    // The rest as it comes, by each.
    let upload = File::of(b"more").create(channel);
    let code_hash = invite_code_hash(b"in").to_vec();
    let rest = [
        ("GetHead", Request::GetHead(Default::default())),
        (
            "GetEntries",
            Request::GetEntries(pb::GetEntries {
                from_start: true,
                limit: 500,
                ..Default::default()
            }),
        ),
        (
            "PublishIdentity",
            Request::PublishIdentity(Default::default()),
        ),
        (
            "PreviewInvite",
            Request::PreviewInvite(pb::PreviewInvite { code_hash }),
        ),
        (
            "PublishKeyPackages",
            Request::PublishKeyPackages(Default::default()),
        ),
        (
            "ClaimKeyPackage",
            Request::ClaimKeyPackage(pb::ClaimKeyPackage {
                device_key: owner.device.public().to_vec(),
            }),
        ),
        (
            "GetCommits",
            Request::GetCommits(pb::GetCommits {
                channel,
                limit: 10,
                ..Default::default()
            }),
        ),
        ("GetHistory", listed(pb::GetHistory::default())),
        (
            "ClaimKeyringRequest",
            Request::ClaimKeyringRequest(pb::ClaimKeyringRequest {
                channel,
                message_id: root,
            }),
        ),
        (
            "GetWelcome",
            Request::GetWelcome(pb::GetWelcome {
                channel,
                ..Default::default()
            }),
        ),
        (
            "GetAttestations",
            Request::GetAttestations(Default::default()),
        ),
        ("GetPresence", Request::GetPresence(Default::default())),
        (
            "JoinVoice",
            Request::JoinVoice(pb::JoinVoice {
                channel,
                ..Default::default()
            }),
        ),
        ("GetVoice", Request::GetVoice(Default::default())),
        ("CreateUpload", Request::CreateUpload(upload)),
        (
            "RemoveUpload",
            Request::RemoveUpload(pb::RemoveUpload {
                blob: vec![1; 16],
                ..Default::default()
            }),
        ),
        (
            "SubmitCommitPart",
            Request::SubmitCommitPart(pb::SubmitCommitPart {
                last: true,
                bytes: vec![1],
                ..Default::default()
            }),
        ),
        (
            "ClaimCommit",
            Request::ClaimCommit(pb::ClaimCommit {
                group: channel,
                head_sequence: channel,
                ..Default::default()
            }),
        ),
        (
            "GetSegments",
            Request::GetSegments(pb::GetSegments {
                channel,
                ..Default::default()
            }),
        ),
        ("GetGroups", Request::GetGroups(Default::default())),
        (
            "CallPresence",
            Request::CallPresence(pb::CallPresence {
                channel,
                here: true,
            }),
        ),
        (
            "SetWake",
            Request::SetWake(pb::SetWake {
                token: vec![1; 16],
                ..Default::default()
            }),
        ),
        ("SetReportKey", Request::SetReportKey(Default::default())),
        (
            "GetReportKeys",
            Request::GetReportKeys(pb::GetReportKeys { channel }),
        ),
        (
            "SubmitReport",
            Request::SubmitReport(pb::SubmitReport {
                channel,
                message: root,
                ..Default::default()
            }),
        ),
        ("GetReports", Request::GetReports(Default::default())),
        (
            "CloseReport",
            Request::CloseReport(pb::CloseReport { id: 1 }),
        ),
        ("LeaveReport", Request::LeaveReport(Default::default())),
        ("GatherReports", Request::GatherReports(Default::default())),
        (
            "SetStatus",
            Request::SetStatus(pb::SetStatus {
                sealed: Some(vec![1; 100]),
                ..Default::default()
            }),
        ),
        ("GetStatuses", Request::GetStatuses(Default::default())),
        ("GetHostState", Request::GetHostState(Default::default())),
        ("AskHost", Request::AskHost(Default::default())),
        (
            "AddAnew",
            Request::AddAnew(pb::AddAnew {
                group: channel,
                ..Default::default()
            }),
        ),
        ("GetSendTokens", Request::GetSendTokens(Default::default())),
        (
            "GetWebhookPosts",
            Request::GetWebhookPosts(pb::GetWebhookPosts {}),
        ),
        ("SendMessage", Request::SendMessage(text(epoch))),
    ];
    let mut stranger = Client::login(&server, &Person::new()).await.0;
    if elsewhere.is_some() {
        stranger.open_space(space).await.unwrap();
        stranger.space = space;
    }
    for (what, request) in rest {
        for (who, client) in [
            ("the owner", &mut o),
            ("a member", &mut m),
            ("someone banned", &mut b),
            ("a stranger", &mut stranger),
        ] {
            let mut answer = client.request(request.clone()).await;
            // So many at once are more than an app asks.
            for _ in 0..20 {
                if !matches!(&answer, Err(e) if code(e) == ErrorCode::RateLimited) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                answer = client.request(request.clone()).await;
            }
            out.push((what, format!("{who}: {}", outcome(&answer))));
        }
    }

    // Whoever manages it is asked to end the tokens of an account that ended.
    make_strangers_account(&server, &member, "eve").await;
    moose_server::operator::suspend(&server.pool, "eve")
        .await
        .unwrap();
    let asked = |e| matches!(e, pb::event::Event::RenewRights(_)).then_some(());
    told(&mut o, asked, "tokens to end").await;
    out
}

fn wake_everyone() -> pb::Wake {
    pb::Wake {
        everyone: true,
        ..Default::default()
    }
}

/// A community taken over by another server has a number there, and loses
/// nothing by it.
#[tokio::test]
async fn a_community_under_another_number_does_all_that_one_at_home_does() {
    let (home, elsewhere) = tokio::join!(every_request(None), every_request(Some(7)));
    assert_eq!(home.len(), elsewhere.len());
    let differ: Vec<_> = home
        .iter()
        .zip(&elsewhere)
        .filter(|(a, b)| a != b)
        // Asked of the server and not of a community.
        .filter(|(a, _)| !["GetHostState", "AskHost"].contains(&a.0))
        .collect();
    assert!(differ.is_empty(), "{differ:#?}");
    for (what, came_of_it) in &home[..24] {
        assert!(
            !came_of_it.starts_with("refused") || what.contains("twice"),
            "{what}: {came_of_it}"
        );
    }
}

/// A community that moved here takes posts like the server's own, also before
/// anybody's app asked for them, and gives them to who asks.
#[tokio::test]
async fn a_post_to_a_community_that_moved_here_is_taken() {
    let (server, owner, mut o) = founded_with(|c| c.bots = true).await;
    let pool = server.pool.clone();
    let entry = o.entry(&owner.identity, text_channel("ci")).await;
    let channel = o.submit(entry).await.unwrap().sequence;
    let hook = |token: &[u8]| {
        Change::CreateWebhook(pb::CreateWebhook {
            channel,
            name: "CI".into(),
            token_hash: Sha256::digest(token).to_vec(),
            relay_bot: vec![],
        })
    };
    let entry = o.entry(&owner.identity, hook(b"token")).await;
    let id = o.submit(entry).await.unwrap().sequence;
    drop(o);
    server.stop().await;
    sqlx::query("INSERT INTO spaces (id, creator, kind) VALUES (77, $1, 0)")
        .bind(owner.id().to_vec())
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE governance_log SET space = 77")
        .execute(&pool)
        .await
        .unwrap();
    let server = TestServer::start_configured(pool, |c| c.bots = true).await;
    let (mut o, _) = Client::login(&server, &owner).await;
    o.open_space(77).await.unwrap();
    o.space = 77;
    use base64::Engine as _;
    let post = async |token: &[u8]| {
        let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(token);
        let url = format!("http://{}/v1/hooks/{id}/{token}", server.addr);
        let posted = reqwest::Client::new().post(url);
        let posted = posted.body(r#"{"content":"built"}"#).send().await.unwrap();
        posted.status().as_u16()
    };
    let kept = async || -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM webhook_posts")
            .fetch_one(&server.pool)
            .await
            .unwrap()
    };
    assert_eq!((post(b"token").await, kept().await), (204, 1));
    let ask = Request::GetWebhookPosts(pb::GetWebhookPosts {});
    let Reply::WebhookPosts(posts) = o.request(ask).await.unwrap() else {
        panic!("not the posts");
    };
    let posts: Vec<_> = posts.posts.iter().map(|p| p.content.as_str()).collect();
    assert_eq!(posts, ["built"]);
    // One nobody passed on goes after its day.
    sqlx::query("UPDATE webhook_posts SET received_at = received_at - 90000")
        .execute(&server.pool)
        .await
        .unwrap();
    moose_server::webhooks::expire(&server.app).await.unwrap();
    assert_eq!(kept().await, 0);

    // Who tries tokens is told to wait, and keeps nobody else on that
    // network from posting.
    let mut told = Vec::new();
    for _ in 0..80 {
        told.push(post(b"wrong").await);
    }
    assert_eq!((told[0], told[79]), (404, 429), "{told:?}");
    assert_eq!(post(b"token").await, 204);
}

/// Where a community's log can't be read, its webhooks aren't said to be
/// gone, on which some services delete them, and no post stays past its day.
#[tokio::test]
async fn a_community_that_cant_be_read_keeps_no_post_and_loses_no_webhook() {
    let (server, owner, o) = founded_with(|c| c.bots = true).await;
    let pool = server.pool.clone();
    drop(o);
    server.stop().await;
    for sql in [
        "INSERT INTO spaces (id, creator, kind) VALUES (77, $1, 0), (78, $1, 0)",
        "INSERT INTO governance_log (space, sequence, hash, entry)
         SELECT 77, 0, sha256($1), 'x'",
        "INSERT INTO webhook_posts (webhook, channel, content, received_at, space)
         SELECT 1, 1, 'x', 1, s FROM unnest(ARRAY[0, 77, 78]) s WHERE $1::bytea IS NOT NULL",
    ] {
        let done = sqlx::query(sql).bind(owner.id().to_vec());
        done.execute(&pool).await.unwrap();
    }
    let server = TestServer::start_configured(pool, |c| c.bots = true).await;
    moose_server::webhooks::expire(&server.app).await.unwrap();
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM webhook_posts")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
    let url = format!("http://{}/v1/hooks/1/dG9rZW4", server.addr);
    let posted = reqwest::Client::new().post(url);
    let posted = posted.body(r#"{"content":"built"}"#).send().await.unwrap();
    assert_eq!(posted.status().as_u16(), 503);
}

/// A sealed file is nobody's, so beside the server's own community, where
/// each has a share of the space, it goes signed in; and a conversation,
/// also one that isn't there, takes nothing sealed.
#[tokio::test]
async fn beside_the_servers_community_no_file_is_uploaded_sealed() {
    let (server, owner, mut client) = founded().await;
    make_home_account(&server, &owner, "owner").await;
    let conversation = client.create_space(pb::SpaceKind::Group).await.unwrap();
    let upload = || Request::CreateUpload(File::of(b"x").create(1));
    for space in [conversation, 99] {
        let refused = sealed_in(&server, space, upload()).await.unwrap_err();
        assert_eq!(code(&refused), ErrorCode::Malformed);
    }
}

#[tokio::test]
async fn a_claim_is_forgotten_no_sooner_than_the_commit_that_names_it() {
    let (server, ..) = founded().await;
    // On which day, and what of it is left by the hourly expiry.
    for (days, left) in [(30, 1), (32, 0)] {
        sqlx::query("DELETE FROM claimed_key_packages")
            .execute(&server.pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO claimed_key_packages (space, device_key, reference, claimed_at)
             VALUES (0, '', '', date_trunc('day', now(), 'UTC') - make_interval(days => $1))",
        )
        .bind(days)
        .execute(&server.pool)
        .await
        .unwrap();
        let app = &server.app;
        app.delivery.expire(&app.community).await.unwrap();
        let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM claimed_key_packages")
            .fetch_one(&server.pool)
            .await
            .unwrap();
        assert_eq!(kept, left, "{days} days ago");
    }
}

// -- Signed sending for a while ---------------------------------------------

/// Has texts in `channel` go signed in until `until`, or no more with 0.
async fn signed_until(client: &mut Client, owner: &Person, channel: u64, until: u64) {
    let edit = pb::EditChannel {
        channel,
        signed_until: Some(until),
        ..Default::default()
    };
    client
        .submit_change(&owner.identity, Change::EditChannel(edit))
        .await;
}

/// A text which `secret` takes back.
fn tagged_text(channel: u64, epoch: u64, secret: u8) -> pb::SendMessage {
    pb::SendMessage {
        channel,
        epoch,
        envelope: vec![secret; 100],
        send_id: vec![secret; 16],
        delete_tag: moose_core::deletion::tag(&[secret; 32]).to_vec(),
        ..Default::default()
    }
}

/// Sends `m` signed in: the id it is stored as.
async fn signed_send(client: &mut Client, m: pb::SendMessage) -> u64 {
    match client.request(Request::SendMessage(m)).await.unwrap() {
        Reply::MessageAccepted(a) => a.id,
        other => panic!("unexpected reply {other:?}"),
    }
}

/// The device message `id` says sent it, and until when.
async fn sender_of(server: &TestServer, id: u64) -> (Vec<u8>, Option<i64>) {
    sqlx::query_as("SELECT sender_device, sender_until FROM messages WHERE id = $1")
        .bind(id as i64)
        .fetch_one(&server.pool)
        .await
        .unwrap()
}

/// A sealed deletion of message `id`, which `secret` takes back.
fn sealed_removal(
    channel: u64,
    epoch: u64,
    id: u64,
    secret: u8,
    payment: pb::TokenPayment,
) -> Request {
    Request::SendMessage(pb::SendMessage {
        channel,
        epoch,
        envelope: vec![0; 100],
        deletes: vec![pb::Deletion {
            id,
            secret: vec![secret; 32],
        }],
        payment: Some(payment),
        ..Default::default()
    })
}

#[tokio::test]
async fn tokens_from_before_dont_pay_while_it_is_on() {
    let (server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let epoch = group.epoch();
    let wanted = [(Class::Send, channel, 2), (Class::Control, channel, 1)];
    let (before, mut tokens) = fetch_tokens(&mut client, &wanted).await;
    let (send, control) = (tokens.remove(0), tokens.remove(0));
    signed_until(&mut client, &owner, channel, now() + 3600).await;

    let text = |n: usize| {
        let pay = payment(&before, &send[n..=n]);
        sealed_text(channel, epoch, vec![1; 10], vec![1; 16], pay)
    };
    let err = sealed(&server, text(0)).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::SendSignedIn);
    // A control message is no deletion of one's own either.
    let keys = Request::SendMessage(pb::SendMessage {
        channel,
        epoch,
        envelope: vec![1; 10],
        control: true,
        payment: Some(payment(&before, &control)),
        ..Default::default()
    });
    let err = sealed(&server, keys).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::SendSignedIn);
    let wanted = [
        (Class::Send, channel, 1),
        (Class::SendFiles, channel, 1),
        (Class::MentionAll, channel, 1),
        (Class::Control, channel, 1),
    ];
    let (_, tokens) = fetch_tokens(&mut client, &wanted).await;
    let given: Vec<usize> = tokens.iter().map(Vec::len).collect();
    assert_eq!(given, [0, 0, 0, 1]);

    // Ended, what was given before it stays refused: the rights moved.
    signed_until(&mut client, &owner, channel, 0).await;
    let err = sealed(&server, text(1)).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::StaleToken);
}

#[tokio::test]
async fn a_deletion_still_goes_sealed() {
    let (server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let epoch = group.epoch();
    let (answer, tokens) = fetch_tokens(&mut client, &[(Class::Send, channel, 1)]).await;
    let text = Request::SendMessage(pb::SendMessage {
        payment: Some(payment(&answer, &tokens[0])),
        ..tagged_text(channel, epoch, 7)
    });
    let Reply::MessageAccepted(sent) = sealed(&server, text).await.unwrap() else {
        panic!("not accepted");
    };
    let id = sent.id;
    signed_until(&mut client, &owner, channel, now() + 3600).await;
    let (answer, tokens) = fetch_tokens(&mut client, &[(Class::Control, channel, 1)]).await;
    let removal = sealed_removal(channel, epoch, id, 7, payment(&answer, &tokens[0]));
    let Reply::MessageAccepted(gone) = sealed(&server, removal).await.unwrap() else {
        panic!("not accepted");
    };
    assert_eq!(gone.deleted, [id]);
}

#[tokio::test]
async fn the_sender_is_forgotten_after_seven_days_and_can_still_delete() {
    let (server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let epoch = group.epoch();
    signed_until(&mut client, &owner, channel, now() + 3600).await;
    let sent_at = now();
    let id = signed_send(&mut client, tagged_text(channel, epoch, 7)).await;
    let (device, until) = sender_of(&server, id).await;
    assert_eq!(device, owner.device.public().as_bytes());
    let until = until.expect("kept for a while") as u64;
    let week = 7 * 24 * 3600;
    assert!((sent_at + week..=now() + week).contains(&until), "{until}");

    let forget = moose_server::delivery::senders::forget_week_old;
    forget(&server.pool, until - 1).await.unwrap();
    assert!(!sender_of(&server, id).await.0.is_empty());
    forget(&server.pool, until).await.unwrap();
    assert_eq!(sender_of(&server, id).await, (vec![], None));

    // Sent again, as where its answer was lost, it is still the one stored.
    let again = signed_send(&mut client, tagged_text(channel, epoch, 7)).await;
    assert_eq!(again, id);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM messages WHERE NOT control")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(count, 1);

    let (answer, tokens) = fetch_tokens(&mut client, &[(Class::Control, channel, 1)]).await;
    let removal = sealed_removal(channel, epoch, id, 7, payment(&answer, &tokens[0]));
    let Reply::MessageAccepted(gone) = sealed(&server, removal).await.unwrap() else {
        panic!("not accepted");
    };
    assert_eq!(gone.deleted, [id]);
}

/// With no signed sending on: a text an app sends signed in for another
/// reason, over its limit or for want of tokens.
#[tokio::test]
async fn a_text_over_the_limit_keeps_its_sender_for_seven_days_and_no_copy_has_it() {
    let (server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let epoch = group.epoch();
    let file = File::of(b"a picture");
    let blob = uploaded(&server, &mut client, channel, &file).await;
    let m = pb::SendMessage {
        attachments: vec![blob.clone()],
        ..tagged_text(channel, epoch, 7)
    };
    let id = signed_send(&mut client, m).await;
    let (device, until) = sender_of(&server, id).await;
    assert_eq!(device, owner.device.public().as_bytes());
    assert!(until.is_some());
    // Its file never says who sent it, here or in a copy.
    let uploader: Vec<u8> = sqlx::query_scalar("SELECT uploader FROM blobs WHERE id = $1")
        .bind(&blob)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(uploader, Vec::<u8>::new());
}

#[tokio::test]
async fn slow_mode_and_libraries_keep_theirs() {
    let (server, owner, mut client) = founded_per_channel().await;
    let library = pb::CreateChannel {
        name: "downloads".into(),
        library: true,
        ..Default::default()
    };
    let (library, _, group, _) = channel_made_with_group(&owner, &mut client, library).await;
    let id = signed_send(&mut client, tagged_text(library, group.epoch(), 1)).await;
    let (device, until) = sender_of(&server, id).await;
    assert_eq!(device, owner.device.public().as_bytes());
    assert_eq!(until, None);

    let (channel, _, group, _) = channel_with_group(&owner, &mut client).await;
    let edit = pb::EditChannel {
        channel,
        slowmode_seconds: Some(30),
        ..Default::default()
    };
    client
        .submit_change(&owner.identity, Change::EditChannel(edit))
        .await;
    let id = signed_send(&mut client, tagged_text(channel, group.epoch(), 2)).await;
    let (device, until) = sender_of(&server, id).await;
    assert_eq!(device, owner.device.public().as_bytes());
    assert_eq!(until, None);
}
