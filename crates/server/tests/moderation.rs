//! Moderation on the server: slow mode, the verification wait counted
//! from when this server stored a join, and reports to moderators.
//!
//! Set COMVOIP_TEST_DATABASE_URL as tests/gateway.rs says.

mod common;

use common::*;
use comvoip_core::report::report_key;

// -- Helpers ----------------------------------------------------------------

impl Client {
    async fn send_text(
        &mut self,
        channel: u64,
        epoch: u64,
        envelope: Vec<u8>,
        control: bool,
        send_id: Vec<u8>,
    ) -> Result<pb::MessageAccepted, pb::Error> {
        let request = Request::SendMessage(pb::SendMessage {
            payment: None,
            attach_secrets: vec![],
            channel,
            epoch,
            envelope,
            control,
            send_id,
            attachments: vec![],
            wake: None,
            thread: 0,
            pins: false,
            webhook_post: 0,
        });
        self.request(request).await.map(|r| match r {
            Reply::MessageAccepted(m) => m,
            other => panic!("unexpected reply {other:?}"),
        })
    }

    async fn ok(&mut self, request: Request) -> Result<(), pb::Error> {
        self.request(request).await.map(|r| match r {
            Reply::Ok(_) => (),
            other => panic!("unexpected reply {other:?}"),
        })
    }

    async fn report_keys(&mut self, channel: u64) -> Result<Vec<Signed>, pb::Error> {
        let request = Request::GetReportKeys(pb::GetReportKeys { channel });
        self.request(request).await.map(|r| match r {
            Reply::ReportKeys(k) => k.keys,
            other => panic!("unexpected reply {other:?}"),
        })
    }

    async fn report(
        &mut self,
        channel: u64,
        message: u64,
        to: &[&Person],
    ) -> Result<(), pb::Error> {
        let copies = to
            .iter()
            .map(|p| pb::ReportCopy {
                device: p.device.public().to_vec(),
                sealed: vec![9; 64],
            })
            .collect();
        self.ok(Request::SubmitReport(pb::SubmitReport {
            channel,
            message,
            copies,
        }))
        .await
    }

    async fn reports(&mut self) -> Vec<pb::Report> {
        match self
            .request(Request::GetReports(pb::GetReports {}))
            .await
            .unwrap()
        {
            Reply::Reports(r) => r.reports,
            other => panic!("unexpected reply {other:?}"),
        }
    }

    async fn submit_change(&mut self, author: &SigningKey, change: Change) -> u64 {
        let entry = self.entry(author, change).await;
        self.submit(entry).await.unwrap().sequence
    }
}

fn text_channel(slowmode_seconds: u32) -> Change {
    Change::CreateChannel(pb::CreateChannel {
        name: "general".into(),
        slowmode_seconds,
        ..Default::default()
    })
}

/// A channel the owner and a member, Alice, both hold the group of.
async fn shared_channel(
    server: &TestServer,
    owner: &Person,
    owner_client: &mut Client,
    slowmode_seconds: u32,
) -> (u64, Person, Client, u64) {
    let channel = owner_client
        .submit_change(&owner.identity, text_channel(slowmode_seconds))
        .await;
    owner_client
        .submit_change(&owner.identity, invite(b"welcome"))
        .await;
    let alice = Person::new();
    let (mut alice_client, _) = Client::login(server, &alice).await;
    let entry = alice_client
        .entry(&alice.identity, join(&alice, b"welcome"))
        .await;
    alice_client.submit(entry).await.unwrap();
    let package = device(&alice).key_package().unwrap();
    let entries = owner_client.entries().await.unwrap();
    let head = entries.len() as u64 - 1;
    let readers = readers_at(&entries, channel, head);
    let me = device(owner);
    let mut group = me.create_group(channel, 0, readers.head).unwrap();
    let commit = me
        .reconcile(
            &mut group,
            &readers,
            &|d| (*d == alice.device.public()).then(|| package.clone()),
            false,
        )
        .unwrap()
        .expect("the group adds Alice");
    let submit = pb::SubmitCommit {
        group: 0,
        channel,
        epoch: group.epoch(),
        commit: commit.commit,
        welcome: commit.welcome.unwrap_or_default(),
        head_sequence: readers.head.sequence,
        call: false,
        tree: commit.tree.unwrap_or_default(),
    };
    let epoch = match owner_client
        .request(Request::SubmitCommit(submit))
        .await
        .unwrap()
    {
        Reply::CommitAccepted(a) => a.epoch,
        other => panic!("unexpected reply {other:?}"),
    };
    (channel, alice, alice_client, epoch)
}

fn set_key(person: &Person, signer: &SigningKey) -> Request {
    let mut key = report_key(&person.device);
    if signer.public() != person.device.public() {
        key = signer.sign(Purpose::ReportKey, key.body);
    }
    Request::SetReportKey(pb::SetReportKey { key: Some(key) })
}

// -- Slow mode --------------------------------------------------------------

#[tokio::test]
async fn slow_mode_holds_a_member_back_from_their_last_text_but_not_a_retry_or_a_key_message() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, _alice, mut alice, epoch) =
        shared_channel(&server, &owner, &mut owner_client, 2).await;

    let first = alice
        .send_text(channel, epoch, vec![1; 32], false, vec![7; 16])
        .await
        .unwrap();
    let err = alice
        .send_text(channel, epoch, vec![2; 32], false, vec![])
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::RateLimited);
    assert!(err.message.contains("Slow mode"), "{}", err.message);
    // A retry of the stored text is answered as before, not slowed.
    let again = alice
        .send_text(channel, epoch, vec![1; 32], false, vec![7; 16])
        .await
        .unwrap();
    assert_eq!(again, first);
    // Key messages are never slowed: they keep the channel readable.
    alice
        .send_text(channel, epoch, vec![3; 32], true, vec![])
        .await
        .unwrap();

    // Past the interval she may send again, and is then held back from
    // that newer text.
    tokio::time::sleep(std::time::Duration::from_millis(2_100)).await;
    alice
        .send_text(channel, epoch, vec![4; 32], false, vec![])
        .await
        .unwrap();
    let err = alice
        .send_text(channel, epoch, vec![5; 32], false, vec![])
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::RateLimited);
}

// -- Verification wait ------------------------------------------------------

#[tokio::test]
async fn the_verification_wait_counts_from_when_this_server_stored_a_join_dated_earlier() {
    // A log made an hour ago elsewhere and stored here just now, as a
    // relayed join would be: the join's own time is long past the wait.
    let pool = fresh_database().await;
    let (owner, alice) = (Person::new(), Person::new());
    let then = now() - 3600;
    let changes = [
        Change::Found(pb::Found {
            name: "Friends".into(),
            owner_document: Some(owner.document(1, vec![])),
            ..Default::default()
        }),
        text_channel(0),
        Change::SetCommunity(pb::SetCommunity {
            verification_level: Some(pb::VerificationLevel::Wait as i32),
            ..Default::default()
        }),
        invite(b"welcome"),
        join(&alice, b"welcome"),
    ];
    let mut previous = None;
    for (sequence, change) in changes.into_iter().enumerate() {
        let author = if sequence == 4 { &alice } else { &owner };
        let signed = sign_entry(&author.identity, sequence as u64, previous, then, change);
        let hash = entry_hash(&signed);
        sqlx::query(
            "INSERT INTO governance_log (space, sequence, hash, entry) VALUES (0, $1, $2, $3)",
        )
        .bind(sequence as i64)
        .bind(hash.as_slice())
        .bind(signed.encode_to_vec())
        .execute(&pool)
        .await
        .unwrap();
        previous = Some(hash);
    }
    let channel = 1;

    // Stored now: held back, so refused before any group is looked at.
    let server = TestServer::start_on(pool).await;
    let (mut client, _) = Client::login(&server, &alice).await;
    let err = client
        .send_text(channel, 0, vec![1], false, vec![])
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);

    // Stored eleven minutes ago: past the wait, so only the missing group
    // stops the text.
    sqlx::query(
        "UPDATE governance_log SET appended_at = now() - interval '11 minutes' WHERE sequence = 4",
    )
    .execute(&server.pool)
    .await
    .unwrap();
    let server = server.restart().await;
    let (mut client, _) = Client::login(&server, &alice).await;
    let err = client
        .send_text(channel, 0, vec![1], false, vec![])
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::GroupBehind);
}

// -- Reports ----------------------------------------------------------------

#[tokio::test]
async fn a_report_reaches_only_moderator_devices_and_goes_when_closed_or_its_message_is_deleted() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, alice, mut alice_client, epoch) =
        shared_channel(&server, &owner, &mut owner_client, 0).await;
    let outsider = Person::new();
    let (mut outsider_client, _) = Client::login(&server, &outsider).await;

    // A report key is taken only signed by the device signed in.
    let err = alice_client
        .ok(set_key(&alice, &owner.device))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::BadSignature);
    let err = alice_client
        .ok(set_key(&owner, &owner.device))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::BadSignature);
    owner_client
        .ok(set_key(&owner, &owner.device))
        .await
        .unwrap();
    alice_client
        .ok(set_key(&alice, &alice.device))
        .await
        .unwrap();

    // Readers get the keys of moderators' devices alone; others nothing.
    assert_eq!(
        alice_client.report_keys(channel).await.unwrap(),
        [report_key(&owner.device)]
    );
    let err = outsider_client.report_keys(channel).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);

    let message = owner_client
        .send_text(channel, epoch, vec![1; 32], false, vec![])
        .await
        .unwrap()
        .id;
    // A copy for a device that moderates nothing here is refused, as is a
    // report from someone who doesn't read the channel, or of a message
    // that isn't stored.
    let err = alice_client
        .report(channel, message, &[&owner, &alice])
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    let err = outsider_client
        .report(channel, message, &[&owner])
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    let err = alice_client
        .report(channel, message + 1000, &[&owner])
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotFound);

    alice_client
        .report(channel, message, &[&owner])
        .await
        .unwrap();
    owner_client
        .event_where(|e| match e {
            pb::event::Event::ReportsChanged(_) => Some(()),
            _ => None,
        })
        .await;
    let listed = owner_client.reports().await;
    assert_eq!(listed.len(), 1);
    let report = &listed[0];
    assert_eq!(
        (report.channel, report.message, report.epoch),
        (channel, message, epoch)
    );
    assert_eq!(report.sender_device, owner.device.public().to_vec());
    assert_eq!(report.sealed, vec![9; 64]);
    // A member who moderates nothing lists none, and can't close it.
    assert!(alice_client.reports().await.is_empty());
    let close = |id| Request::CloseReport(pb::CloseReport { id });
    let err = alice_client.ok(close(report.id)).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    owner_client.ok(close(report.id)).await.unwrap();
    let err = owner_client.ok(close(report.id)).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotFound);

    // Deleting the message removes its reports with it.
    alice_client
        .report(channel, message, &[&owner])
        .await
        .unwrap();
    assert_eq!(owner_client.reports().await.len(), 1);
    owner_client
        .submit_change(
            &owner.identity,
            Change::DeleteMessage(pb::DeleteMessage {
                channel,
                message_id: message.to_be_bytes().to_vec(),
            }),
        )
        .await;
    assert!(owner_client.reports().await.is_empty());
    let stored: i64 = sqlx::query_scalar("SELECT count(*) FROM report_copies")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(stored, 0);
}

#[tokio::test]
async fn a_member_files_at_most_ten_reports_an_hour_and_reports_go_after_thirty_days() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, _alice, mut alice_client, epoch) =
        shared_channel(&server, &owner, &mut owner_client, 0).await;
    let message = owner_client
        .send_text(channel, epoch, vec![1; 32], false, vec![])
        .await
        .unwrap()
        .id;
    for _ in 0..10 {
        alice_client
            .report(channel, message, &[&owner])
            .await
            .unwrap();
    }
    let err = alice_client
        .report(channel, message, &[&owner])
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::RateLimited);
    assert_eq!(owner_client.reports().await.len(), 10);

    let day = 86_400;
    comvoip_server::reports::expire(&server.pool, now() + 30 * day - 60)
        .await
        .unwrap();
    assert_eq!(owner_client.reports().await.len(), 10);
    comvoip_server::reports::expire(&server.pool, now() + 30 * day + 60)
        .await
        .unwrap();
    assert!(owner_client.reports().await.is_empty());
}
