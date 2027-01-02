//! Moderation on the server: slow mode, the verification wait counted
//! from when this server stored a join, and reports to moderators.
//!
//! Set MOOSE_TEST_DATABASE_URL as tests/gateway.rs says.

mod common;

use common::tokens::*;
use common::*;
use moose_core::permissions::Permissions;
use moose_core::report::{MAX_BODY_BYTES, report_key};
use moose_server::gateway::MAX_FRAME_BYTES;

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
            ..Default::default()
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

    async fn report_keys(&mut self) -> Result<Vec<Signed>, pb::Error> {
        let request = Request::GetReportKeys(pb::GetReportKeys {});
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
            body: vec![8; 64],
            ..Default::default()
        }))
        .await
    }

    async fn reports(&mut self) -> Vec<pb::Report> {
        match self
            .request(Request::GetReports(pb::GetReports { closed: false }))
            .await
            .unwrap()
        {
            Reply::Reports(r) => r.reports,
            other => panic!("unexpected reply {other:?}"),
        }
    }

    async fn submit_change(&mut self, author: Signer<'_>, change: Change) -> u64 {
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
        .submit_change(owner.signer(), text_channel(slowmode_seconds))
        .await;
    owner_client
        .submit_change(owner.signer(), invite(b"welcome"))
        .await;
    let alice = Person::new();
    let (mut alice_client, _) = Client::login(server, &alice).await;
    let entry = alice_client
        .entry(alice.signer(), join(&alice, b"welcome"))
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
        unreadable_at: None,
        links: Vec::new(),
        group: 0,
        channel,
        epoch: group.epoch(),
        commit: commit.commit,
        welcome: commit.welcome.unwrap_or_default(),
        head_sequence: readers.head.sequence,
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
        shared_channel(&server, &owner, &mut owner_client, 60).await;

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
    sqlx::query("UPDATE slow_turns SET wrote_at = wrote_at - 61, ends_at = ends_at - 61")
        .execute(&server.pool)
        .await
        .unwrap();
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

/// A new interval holds from when it is set for whoever waits then, and
/// brings back nobody's wait that is over.
#[tokio::test]
async fn a_changed_interval_holds_for_those_who_wait() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, _alice, mut alice, epoch) =
        shared_channel(&server, &owner, &mut owner_client, 60).await;
    let slow = |seconds| {
        Change::EditChannel(pb::EditChannel {
            channel,
            slowmode_seconds: Some(seconds),
            ..Default::default()
        })
    };
    let passed = |by: i64| {
        sqlx::query("UPDATE slow_turns SET wrote_at = wrote_at - $1, ends_at = ends_at - $1")
            .bind(by)
            .execute(&server.pool)
    };
    alice
        .send_text(channel, epoch, vec![1; 32], false, vec![])
        .await
        .unwrap();
    owner_client.submit_change(owner.signer(), slow(3600)).await;
    passed(61).await.unwrap();
    let err = alice
        .send_text(channel, epoch, vec![2; 32], false, vec![])
        .await
        .unwrap_err();
    let wait = err.slow_mode_seconds;
    assert!((3_400..=3_539).contains(&wait), "{wait}");
    owner_client.submit_change(owner.signer(), slow(30)).await;
    alice
        .send_text(channel, epoch, vec![3; 32], false, vec![])
        .await
        .unwrap();
    passed(31).await.unwrap();
    owner_client.submit_change(owner.signer(), slow(3600)).await;
    alice
        .send_text(channel, epoch, vec![4; 32], false, vec![])
        .await
        .unwrap();
}

/// A server's clock that was a day ahead and is right again: what was written
/// meanwhile holds nobody back, and what was written since does, for as long
/// as the server says.
#[tokio::test]
async fn slow_mode_lasts_as_long_as_it_says_after_the_servers_clock_was_ahead() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, _alice, mut alice, epoch) =
        shared_channel(&server, &owner, &mut owner_client, 60).await;
    let stored = |by: i64| {
        sqlx::query("UPDATE slow_turns SET wrote_at = wrote_at + $1, ends_at = ends_at + $1")
            .bind(by)
            .execute(&server.pool)
    };
    alice
        .send_text(channel, epoch, vec![1; 32], false, vec![1; 16])
        .await
        .unwrap();
    stored(86_400).await.unwrap();
    let second = alice
        .send_text(channel, epoch, vec![2; 32], false, vec![2; 16])
        .await;
    second.expect("a text from tomorrow holds nobody back");
    // The one of just now counts.
    let err = alice
        .send_text(channel, epoch, vec![3; 32], false, vec![3; 16])
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::RateLimited);
    let wait = i64::from(err.slow_mode_seconds);
    assert!((1..=60).contains(&wait), "{wait}");
    // Once that has passed, she may write again.
    stored(-wait).await.unwrap();
    alice
        .send_text(channel, epoch, vec![3; 32], false, vec![3; 16])
        .await
        .unwrap();
}

// -- Verification wait ------------------------------------------------------

#[tokio::test]
async fn the_verification_wait_counts_from_when_this_server_stored_a_join_dated_earlier() {
    // A log made an hour ago elsewhere and stored here just now, as a
    // relayed join would be: the join's own time is long past the wait.
    let pool = fresh_database().await;
    let then = now() - 3600;
    let (owner, alice) = (Person::at(then), Person::at(then));
    let changes = [
        Change::Found(pb::Found {
            sealed_own_name: sealed_name(),
            name: "Friends".into(),
            steps: owner.state.signed(),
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
        let signed = sign_entry(author.signer(), sequence as u64, previous, then, change);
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

    // Members get the keys of moderators' devices alone; others nothing.
    assert_eq!(
        alice_client.report_keys().await.unwrap(),
        [report_key(&owner.device)]
    );
    let err = outsider_client.report_keys().await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotAMember);

    let message = alice_client
        .send_text(channel, epoch, vec![1; 32], false, vec![])
        .await
        .unwrap()
        .id;
    // A copy for a device that moderates nothing here is refused, as is a
    // report of a message that isn't stored.
    let err = alice_client
        .report(channel, message, &[&owner, &alice])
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
    assert_eq!(report.sender_device, alice.device.public().to_vec());
    assert_eq!((&report.sealed, &report.body), (&vec![9; 64], &vec![8; 64]));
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
            owner.signer(),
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

/// A report shows a token and a pass, and no row tells who filed it. One sent
/// again is stored once, and an eleventh in an hour isn't taken.
#[tokio::test]
async fn report_names_nobody_to_the_server() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, alice, mut alice_client, epoch) =
        shared_channel(&server, &owner, &mut owner_client, 0).await;
    let message = alice_client
        .send_text(channel, epoch, vec![1; 32], false, vec![])
        .await
        .unwrap()
        .id;
    let pass = pass_for(&mut alice_client, channel).await.unwrap();
    // More at once than an hour holds is none, and takes none of it.
    let (_, many) = fetch_tokens(&mut alice_client, &[(Class::Report, 0, 64)]).await;
    assert!(many[0].is_empty());
    let (answer, tokens) = fetch_tokens(&mut alice_client, &[(Class::Report, 0, 10)]).await;
    let report = |payment, pass| {
        Request::SubmitReport(pb::SubmitReport {
            channel,
            message,
            copies: vec![pb::ReportCopy {
                device: owner.device.public().to_vec(),
                sealed: vec![9; 64],
            }],
            body: vec![8; 64],
            payment,
            pass,
        })
    };
    let paid = |n: usize| Some(payment(&answer, &tokens[0][n..=n]));

    // Signed in, or without either of them, it is none.
    let signed = alice_client.ask(report(paid(0), Some(pass.clone()))).await;
    assert_eq!(code(&signed.unwrap_err()), ErrorCode::Malformed);
    for request in [report(None, Some(pass.clone())), report(paid(0), None)] {
        let err = sealed(&server, request).await.unwrap_err();
        assert_eq!(code(&err), ErrorCode::Malformed);
    }
    for _ in 0..2 {
        let taken = sealed(&server, report(paid(0), Some(pass.clone()))).await;
        assert!(matches!(taken, Ok(Reply::Ok(_))), "{taken:?}");
    }
    assert_eq!(owner_client.reports().await.len(), 1);
    let (_, more) = fetch_tokens(&mut alice_client, &[(Class::Report, 0, 1)]).await;
    assert!(more[0].is_empty());

    for key in [alice.id(), alice.device.public()] {
        for table in ["reports", "report_copies"] {
            let named: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
                "SELECT count(*) FROM {table} t WHERE position(encode($1, 'hex') in t::text) > 0"
            )))
            .bind(key.to_vec())
            .fetch_one(&server.pool)
            .await
            .unwrap();
            assert_eq!(named, 0, "{table}");
        }
    }

    // Banned right after, what was reported stays, and no more is taken.
    let ban = Change::Ban(pb::Ban {
        member: alice.id().to_vec(),
        ..Default::default()
    });
    owner_client.submit_change(owner.signer(), ban).await;
    let late = sealed(&server, report(paid(1), Some(pass))).await;
    assert_eq!(code(&late.unwrap_err()), ErrorCode::StaleToken);
    assert_eq!(owner_client.reports().await.len(), 1);

    let day = 86_400;
    for (at, left) in [(30 * day - 60, 1), (30 * day + 60, 0)] {
        moose_server::reports::expire(&server.pool, now() + at)
            .await
            .unwrap();
        assert_eq!(owner_client.reports().await.len(), left);
    }
}

/// Only who manages a channel's messages is given the token that pins there,
/// and a person's pins aren't taken signed in.
#[tokio::test]
async fn pin_needs_its_token() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, _alice, mut alice_client, epoch) =
        shared_channel(&server, &owner, &mut owner_client, 0).await;
    let (_, given) = fetch_tokens(&mut alice_client, &[(Class::Pin, channel, 1)]).await;
    assert!(given[0].is_empty());
    let pins = |payment| {
        Request::SendMessage(pb::SendMessage {
            channel,
            epoch,
            envelope: vec![6; 10],
            pins: true,
            payment,
            ..Default::default()
        })
    };
    let wanted = [Class::Pin, Class::Control].map(|class| (class, channel, 1));
    let (answer, tokens) = fetch_tokens(&mut owner_client, &wanted).await;
    let err = owner_client.ask(pins(None)).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    let other = sealed(&server, pins(Some(payment(&answer, &tokens[1])))).await;
    assert!(other.is_err());
    sealed(&server, pins(Some(payment(&answer, &tokens[0]))))
        .await
        .unwrap();
    let who: Vec<u8> = sqlx::query_scalar("SELECT sender_device FROM messages WHERE pins")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert!(who.is_empty());
}

/// Profiles come by a pass alone, and of members alone.
#[tokio::test]
async fn profile_asks_for_no_name() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, alice, mut alice_client, _) =
        shared_channel(&server, &owner, &mut owner_client, 0).await;
    let stranger = Person::new();
    for (n, who) in [&owner, &alice, &stranger].into_iter().enumerate() {
        let name = format!("person{n}");
        make_home_account(&server, who, &name).await;
        sqlx::query("INSERT INTO profiles (name, sealed) VALUES ($1, $2)")
            .bind(&name)
            .bind(vec![n as u8; 40])
            .execute(&server.pool)
            .await
            .unwrap();
    }
    let pass = pass_of_class(&mut alice_client, Class::Read, channel).await;
    let accounts = [&owner, &stranger].map(|p| p.id().to_vec()).to_vec();
    let ask = |pass| {
        let accounts = accounts.clone();
        Request::GetProfiles(pb::GetProfiles { accounts, pass })
    };
    for refused in [
        alice_client.ask(ask(pass.clone())).await,
        sealed(&server, ask(None)).await,
    ] {
        assert_eq!(code(&refused.unwrap_err()), ErrorCode::Malformed);
    }
    let Ok(Reply::Profiles(got)) = sealed(&server, ask(pass)).await else {
        panic!("no profiles");
    };
    let expected = pb::AccountProfile {
        account: owner.id().to_vec(),
        sealed: vec![0; 40],
    };
    assert_eq!(got.profiles, [expected]);
}

/// A listing of reports of the largest size fits in a frame: the
/// newest open ones are in it, and older ones come as those are closed.
#[tokio::test]
async fn a_list_of_large_reports_fits_in_a_frame_and_the_rest_come_as_it_shrinks() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, _alice, mut alice_client, epoch) =
        shared_channel(&server, &owner, &mut owner_client, 0).await;
    let message = alice_client
        .send_text(channel, epoch, vec![1; 32], false, vec![])
        .await
        .unwrap()
        .id;
    // Stored at once, past what one member may file in an hour.
    sqlx::query(
        "WITH filed AS (
             INSERT INTO reports (space, channel, message, created_at, closed_at, closed_by, body)
             SELECT 0, $1, $2, $3, CASE WHEN n <= 60 THEN $3::bigint END,
                    CASE WHEN n <= 60 THEN $4::bytea END, $7
             FROM generate_series(1, 270) n ORDER BY n
             RETURNING id)
         INSERT INTO report_copies (space, report, device, sealed)
         SELECT 0, id, $5, $6 FROM filed",
    )
    .bind(channel as i64)
    .bind(message as i64)
    .bind(now() as i64)
    .bind(owner.id().to_vec())
    .bind(owner.device.public().to_vec())
    .bind(vec![9u8; 104])
    .bind(vec![9u8; MAX_BODY_BYTES])
    .execute(&server.pool)
    .await
    .unwrap();
    let open: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM reports WHERE closed_at IS NULL ORDER BY id DESC")
            .fetch_all(&server.pool)
            .await
            .unwrap();
    let listed = async |client: &mut Client| {
        let all = Request::GetReports(pb::GetReports { closed: true });
        let Reply::Reports(r) = client.request(all).await.unwrap() else {
            panic!("no reports");
        };
        assert!(r.encoded_len() < MAX_FRAME_BYTES, "{}", r.encoded_len());
        r.reports.iter().map(|r| r.id as i64).collect::<Vec<_>>()
    };
    let fit = (10 << 20) / MAX_BODY_BYTES;
    assert_eq!(listed(&mut owner_client).await, open[..fit]);
    for id in &open[..3] {
        let close = Request::CloseReport(pb::CloseReport { id: *id as u64 });
        owner_client.ok(close).await.unwrap();
    }
    assert_eq!(listed(&mut owner_client).await, open[3..fit + 3]);
}

// -- A sender's own deletion -------------------------------------------------

impl Client {
    /// Sends a message with `m`'s fields in `channel`.
    async fn place(
        &mut self,
        channel: u64,
        epoch: u64,
        m: pb::SendMessage,
    ) -> Result<pb::MessageAccepted, pb::Error> {
        let request = Request::SendMessage(pb::SendMessage {
            channel,
            epoch,
            envelope: vec![7; 32],
            ..m
        });
        self.request(request).await.map(|r| match r {
            Reply::MessageAccepted(m) => m,
            other => panic!("unexpected reply {other:?}"),
        })
    }

    /// Asks to delete message `id`, giving `secret`.
    async fn delete(
        &mut self,
        channel: u64,
        epoch: u64,
        id: u64,
        secret: [u8; 32],
    ) -> Result<pb::MessageAccepted, pb::Error> {
        let deletes = vec![pb::Deletion {
            id,
            secret: secret.to_vec(),
        }];
        let m = pb::SendMessage {
            deletes,
            ..Default::default()
        };
        self.place(channel, epoch, m).await
    }

    async fn page(&mut self, channel: u64, deleted_roots: bool) -> Vec<pb::StoredMessage> {
        let request = Request::GetHistory(pb::GetHistory {
            channel,
            deleted_roots,
            ..Default::default()
        });
        match self.request(request).await.unwrap() {
            Reply::Messages(mut m) => {
                m.messages.sort_by_key(|m| m.id);
                m.messages
            }
            other => panic!("unexpected reply {other:?}"),
        }
    }
}

fn tagged(secret: [u8; 32]) -> pb::SendMessage {
    pb::SendMessage {
        delete_tag: moose_core::deletion::tag(&secret).to_vec(),
        ..Default::default()
    }
}

async fn ids(server: &TestServer) -> Vec<u64> {
    let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM messages ORDER BY id")
        .fetch_all(&server.pool)
        .await
        .unwrap();
    ids.into_iter().map(|id| id as u64).collect()
}

#[tokio::test]
async fn a_message_is_deleted_only_by_its_secret_or_untagged_by_a_device_of_its_senders() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, _alice, mut alice, epoch) =
        shared_channel(&server, &owner, &mut owner_client, 0).await;
    let mine = owner_client
        .place(channel, epoch, tagged([1; 32]))
        .await
        .unwrap()
        .id;
    let other = owner_client
        .place(channel, epoch, tagged([2; 32]))
        .await
        .unwrap()
        .id;
    let old = owner_client
        .place(channel, epoch, Default::default())
        .await
        .unwrap()
        .id;
    let sealed_old = owner_client
        .place(channel, epoch, Default::default())
        .await
        .unwrap()
        .id;
    sqlx::query("UPDATE messages SET sender_device = '' WHERE id = $1")
        .bind(sealed_old as i64)
        .execute(&server.pool)
        .await
        .unwrap();
    let before = ids(&server).await;

    // Alice knows no secret, and one shown for a message opens no other.
    // Refused whole: nothing is deleted, and no deletion is stored.
    for (id, secret) in [(mine, [9; 32]), (mine, [2; 32]), (old, [9; 32])] {
        let err = alice.delete(channel, epoch, id, secret).await.unwrap_err();
        assert_eq!(code(&err), ErrorCode::NotPermitted);
    }
    let both = pb::SendMessage {
        deletes: [(mine, [1; 32]), (other, [1; 32])]
            .map(|(id, secret): (u64, [u8; 32])| pb::Deletion {
                id,
                secret: secret.to_vec(),
            })
            .to_vec(),
        ..Default::default()
    };
    let err = owner_client.place(channel, epoch, both).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    assert_eq!(ids(&server).await, before);

    let gone = owner_client
        .delete(channel, epoch, mine, [1; 32])
        .await
        .unwrap();
    assert_eq!(gone.deleted, [mine]);
    // Alice, who read the secret off the wire, sends it again: there is
    // nothing more it deletes.
    let again = alice.delete(channel, epoch, mine, [1; 32]).await.unwrap();
    assert_eq!(again.deleted, [mine]);
    let gone = owner_client
        .delete(channel, epoch, old, [9; 32])
        .await
        .unwrap();
    assert_eq!(gone.deleted, [old]);
    // Nobody can show a sealed one without a tag to be theirs, and its
    // sender is told that it stays.
    let kept = owner_client
        .delete(channel, epoch, sealed_old, [9; 32])
        .await
        .unwrap();
    assert!(kept.deleted.is_empty());
    let left = ids(&server).await;
    assert!(left.contains(&other) && left.contains(&sealed_old));
    assert!(!left.contains(&mine) && !left.contains(&old));
}

#[tokio::test]
async fn a_deleted_root_keeps_its_place_while_others_replies_remain_and_nothing_it_said() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, _alice, mut alice, epoch) =
        shared_channel(&server, &owner, &mut owner_client, 0).await;
    let root = owner_client
        .place(channel, epoch, tagged([1; 32]))
        .await
        .unwrap()
        .id;
    let reply = pb::SendMessage {
        thread: root,
        ..tagged([2; 32])
    };
    let reply = alice.place(channel, epoch, reply).await.unwrap().id;
    let deletion = owner_client
        .delete(channel, epoch, root, [1; 32])
        .await
        .unwrap()
        .id;

    // An app that doesn't know of it isn't given a message it can't open.
    let page: Vec<u64> = alice
        .page(channel, false)
        .await
        .iter()
        .map(|m| m.id)
        .collect();
    assert_eq!(page, [deletion]);
    let page = alice.page(channel, true).await;
    assert_eq!((page[0].id, page[0].replies), (root, 1));
    assert!(page[0].envelope.is_empty());
    assert_eq!(
        page[0].deleted_hash,
        moose_core::encryption::envelope_hash(&[7; 32])
    );
    assert!(page[1].deletion);
    let kept: Vec<u8> = sqlx::query_scalar("SELECT envelope FROM messages WHERE id = $1")
        .bind(root as i64)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert!(kept.is_empty());

    // The last reply gone, so is the root's place.
    alice.delete(channel, epoch, reply, [2; 32]).await.unwrap();
    server
        .app
        .delivery
        .expire(&server.app.community)
        .await
        .unwrap();
    assert!(!ids(&server).await.contains(&root));
}

#[tokio::test]
async fn a_reported_message_its_sender_deletes_is_hidden_and_kept_until_the_report_closes() {
    a_reported_message_is_kept_until_the_report_closes(false).await;
}

#[tokio::test]
async fn a_reported_message_whose_time_is_over_is_hidden_and_kept_until_the_report_closes() {
    a_reported_message_is_kept_until_the_report_closes(true).await;
}

async fn a_reported_message_is_kept_until_the_report_closes(timed: bool) {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, alice, mut alice_client, epoch) =
        shared_channel(&server, &owner, &mut owner_client, 0).await;
    for (person, client) in [(&owner, &mut owner_client), (&alice, &mut alice_client)] {
        client.ok(set_key(person, &person.device)).await.unwrap();
    }
    let message = alice_client
        .place(channel, epoch, tagged([1; 32]))
        .await
        .unwrap()
        .id;
    sqlx::query("UPDATE messages SET sender_device = '' WHERE id = $1")
        .bind(message as i64)
        .execute(&server.pool)
        .await
        .unwrap();
    owner_client
        .report(channel, message, &[&owner])
        .await
        .unwrap();
    // A reply keeps the message's place once its evidence goes.
    let reply = pb::SendMessage {
        thread: message,
        ..tagged([2; 32])
    };
    owner_client.place(channel, epoch, reply).await.unwrap();
    if timed {
        sqlx::query("UPDATE messages SET expires_at = 1 WHERE id = $1")
            .bind(message as i64)
            .execute(&server.pool)
            .await
            .unwrap();
        let now = moose_server::gateway::now_seconds();
        moose_server::expiry::sweep(&server.app, now).await.unwrap();
    } else {
        alice_client
            .delete(channel, epoch, message, [1; 32])
            .await
            .unwrap();
    }

    let page = alice_client.page(channel, true).await;
    let served = |m: &pb::StoredMessage| m.id == message && !m.envelope.is_empty();
    assert!(!page.iter().any(served), "still served");
    let err = owner_client
        .report(channel, message, &[&owner])
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotFound);
    // The moderator checks the reported copy against the stored envelope.
    let reports = owner_client.reports().await;
    assert_eq!(reports[0].envelope, vec![7; 32]);
    let close = Request::CloseReport(pb::CloseReport { id: reports[0].id });
    owner_client.ok(close).await.unwrap();
    let kept: Vec<u8> = sqlx::query_scalar("SELECT envelope FROM messages WHERE id = $1")
        .bind(message as i64)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert!(kept.is_empty());
    // Nor is the closed report listed with nothing left to show.
    let closed = Request::GetReports(pb::GetReports { closed: true });
    match owner_client.request(closed).await.unwrap() {
        Reply::Reports(r) => assert!(r.reports.is_empty(), "{r:?}"),
        other => panic!("unexpected reply {other:?}"),
    }
}

#[tokio::test]
async fn one_who_may_not_send_gets_a_deletion_stored_only_for_a_message_of_theirs_it_takes_back() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, alice, mut alice_client, epoch) =
        shared_channel(&server, &owner, &mut owner_client, 0).await;
    let mut placed = Vec::new();
    for m in [tagged([1; 32]), tagged([2; 32]), Default::default()] {
        placed.push(alice_client.place(channel, epoch, m).await.unwrap().id);
    }
    let [first, second, sealed_old] = placed[..] else {
        unreachable!()
    };
    // Sent sealed by an app from before 0.7: no one can show it is theirs.
    sqlx::query("UPDATE messages SET sender_device = '' WHERE id = $1")
        .bind(sealed_old as i64)
        .execute(&server.pool)
        .await
        .unwrap();
    let timeout = Change::Timeout(pb::Timeout {
        member: alice.id().to_vec(),
        until: moose_server::gateway::now_seconds() + 3600,
        ..Default::default()
    });
    owner_client.submit_change(owner.signer(), timeout).await;
    let before = ids(&server).await;
    for id in [4_000_000, sealed_old] {
        let err = alice_client
            .delete(channel, epoch, id, [1; 32])
            .await
            .unwrap_err();
        assert_eq!(code(&err), ErrorCode::NotPermitted);
    }
    assert_eq!(ids(&server).await, before);

    let gone = alice_client
        .delete(channel, epoch, first, [1; 32])
        .await
        .unwrap();
    assert_eq!(gone.deleted, [first]);
    let err = alice_client
        .delete(channel, epoch, first, [1; 32])
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);

    // Two at once for one message: one deletion, not two texts.
    let (mut beside, _) = Client::login(&server, &alice).await;
    let stored = ids(&server).await.len();
    let (a, b) = tokio::join!(
        alice_client.delete(channel, epoch, second, [2; 32]),
        beside.delete(channel, epoch, second, [2; 32])
    );
    assert!(a.is_ok() != b.is_ok(), "{a:?} {b:?}");
    assert_eq!(ids(&server).await.len(), stored);
}

#[tokio::test]
async fn a_secret_deletes_no_message_another_members_device_sent() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, _alice, mut alice, epoch) =
        shared_channel(&server, &owner, &mut owner_client, 0).await;
    let message = owner_client
        .place(channel, epoch, tagged([1; 32]))
        .await
        .unwrap()
        .id;
    // As in a library, where the server keeps whose device sent it.
    sqlx::query("UPDATE messages SET sender_device = $2 WHERE id = $1")
        .bind(message as i64)
        .bind(owner.device.public().to_vec())
        .execute(&server.pool)
        .await
        .unwrap();
    let err = alice
        .delete(channel, epoch, message, [1; 32])
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    assert!(ids(&server).await.contains(&message));
}

#[tokio::test]
async fn deleting_a_text_doesnt_end_the_wait_of_slow_mode() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, _alice, mut alice, epoch) =
        shared_channel(&server, &owner, &mut owner_client, 3600).await;
    let text = alice
        .place(channel, epoch, tagged([1; 32]))
        .await
        .unwrap()
        .id;
    alice.delete(channel, epoch, text, [1; 32]).await.unwrap();
    let err = alice
        .place(channel, epoch, tagged([2; 32]))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::RateLimited);
    // Nor does a deletion that takes nothing back get past it.
    let err = alice
        .delete(channel, epoch, text, [1; 32])
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::RateLimited);
}

#[tokio::test]
async fn a_report_and_a_deletion_at_once_leave_the_evidence_or_no_report() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, alice, mut alice_client, epoch) =
        shared_channel(&server, &owner, &mut owner_client, 0).await;
    for (person, client) in [(&owner, &mut owner_client), (&alice, &mut alice_client)] {
        client.ok(set_key(person, &person.device)).await.unwrap();
    }
    // As many reports as one member files in an hour.
    for round in 0..10u8 {
        let secret = [round; 32];
        let message = alice_client
            .place(channel, epoch, tagged(secret))
            .await
            .unwrap()
            .id;
        let report = async {
            tokio::time::sleep(std::time::Duration::from_micros(u64::from(round) * 300)).await;
            owner_client.report(channel, message, &[&owner]).await
        };
        let (deleted, reported) =
            tokio::join!(alice_client.delete(channel, epoch, message, secret), report);
        deleted.unwrap();
        let left: Option<Vec<u8>> =
            sqlx::query_scalar("SELECT envelope FROM messages WHERE id = $1")
                .bind(message as i64)
                .fetch_optional(&server.pool)
                .await
                .unwrap();
        match reported {
            Ok(()) => assert_eq!(left.expect("the evidence"), [7; 32]),
            Err(e) => {
                assert_eq!(code(&e), ErrorCode::NotFound);
                assert_eq!(left, None);
            }
        }
    }
}

#[tokio::test]
async fn a_deleted_messages_files_leave_the_disk_unless_it_is_reported_and_no_others_do() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, _alice, mut alice, epoch) =
        shared_channel(&server, &owner, &mut owner_client, 0).await;
    let now = moose_server::gateway::now_seconds();
    let dir = server.app.config.media_dir.clone();
    tokio::fs::create_dir_all(&dir).await.unwrap();
    let file = |n: u8| dir.join(format!("{n:02x}").repeat(16));
    sqlx::query("UPDATE media_usage SET bytes = 1000")
        .execute(&server.pool)
        .await
        .unwrap();
    let mut messages = vec![];
    for n in 1..=4u8 {
        let id = owner_client
            .place(channel, epoch, tagged([n; 32]))
            .await
            .unwrap()
            .id;
        messages.push(id);
        sqlx::query(
            "INSERT INTO blobs (id, space, channel, uploader, size, token_hash, token_expires,
                                read_hash, complete, message, attached_at, created_at)
             VALUES ($1, 0, $2, $3, 10, $3, 0, $3, true, $4, $5, $5)",
        )
        .bind(vec![n; 16])
        .bind(channel as i64)
        .bind(vec![n; 32])
        .bind(id as i64)
        .bind(now as i64)
        .execute(&server.pool)
        .await
        .unwrap();
        tokio::fs::write(file(n), b"0123456789").await.unwrap();
    }
    // The second roots a thread with a reply, the third is reported, and
    // the fourth stays.
    let reply = pb::SendMessage {
        thread: messages[1],
        ..tagged([50; 32])
    };
    alice.place(channel, epoch, reply).await.unwrap();
    sqlx::query("INSERT INTO reports (space, channel, message, created_at, body) VALUES (0, $1, $2, $3, '\\x01')")
        .bind(channel as i64)
        .bind(messages[2] as i64)
        .bind(now as i64)
        .execute(&server.pool)
        .await
        .unwrap();
    for n in 1..=3u8 {
        owner_client
            .delete(channel, epoch, messages[usize::from(n) - 1], [n; 32])
            .await
            .unwrap();
    }
    server.app.media.sweep(now).await.unwrap();
    let there = [1, 2, 3, 4].map(|n| file(n).exists());
    assert_eq!(there, [false, false, true, true]);
}

#[tokio::test]
async fn a_repeat_of_a_deleted_message_is_answered_beside_the_sweep_until_its_mark_lapses() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, _alice, _alice_client, epoch) =
        shared_channel(&server, &owner, &mut owner_client, 0).await;
    let text = pb::SendMessage {
        send_id: vec![7; 16],
        ..tagged([1; 32])
    };
    let first = owner_client
        .place(channel, epoch, text.clone())
        .await
        .unwrap();
    // Reported, so the sweep takes the row after the deletion does its part.
    sqlx::query("INSERT INTO reports (space, channel, message, created_at, body) VALUES (0, $1, $2, $3, '\\x01')")
        .bind(channel as i64)
        .bind(first.id as i64)
        .bind(moose_server::gateway::now_seconds() as i64)
        .execute(&server.pool)
        .await
        .unwrap();
    owner_client
        .delete(channel, epoch, first.id, [1; 32])
        .await
        .unwrap();
    assert!(ids(&server).await.contains(&first.id));
    let again = owner_client
        .place(channel, epoch, text.clone())
        .await
        .unwrap();
    assert_eq!((again.id, again.deleted), (first.id, vec![first.id]));
    sqlx::query("DELETE FROM reports")
        .execute(&server.pool)
        .await
        .unwrap();
    let delivery = &server.app.delivery;
    let (swept, again) = tokio::join!(
        delivery.expire(&server.app.community),
        owner_client.place(channel, epoch, text.clone())
    );
    swept.unwrap();
    let again = again.unwrap();
    assert_eq!((again.id, again.deleted), (first.id, vec![first.id]));
    let left = ids(&server).await;
    assert!(!left.contains(&first.id));
    // Whatever else would have it refused now.
    let again = owner_client.place(channel, epoch + 1, text).await.unwrap();
    assert_eq!((again.id, again.deleted), (first.id, vec![first.id]));
    assert_eq!(ids(&server).await, left);

    let marks = async || -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM deleted_sends")
            .fetch_one(&server.pool)
            .await
            .unwrap()
    };
    assert_eq!(marks().await, 1);
    sqlx::query("UPDATE deleted_sends SET deleted_at = now() - interval '181 days'")
        .execute(&server.pool)
        .await
        .unwrap();
    delivery.expire(&server.app.community).await.unwrap();
    assert_eq!(marks().await, 0);
}

/// A server put back to a backup may lack a text its sender still has, whose
/// send id every reader knows.
#[tokio::test]
async fn a_text_is_stored_though_another_member_deleted_one_under_its_send_id() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, _alice, mut alice, epoch) =
        shared_channel(&server, &owner, &mut owner_client, 0).await;
    let text = |secret| pb::SendMessage {
        send_id: vec![5; 16],
        ..tagged(secret)
    };
    let theirs = alice.place(channel, epoch, text([1; 32])).await.unwrap();
    alice
        .delete(channel, epoch, theirs.id, [1; 32])
        .await
        .unwrap();
    let own = owner_client
        .place(channel, epoch, text([2; 32]))
        .await
        .unwrap();
    assert!(own.deleted.is_empty());
    assert!(ids(&server).await.contains(&own.id));
}

#[tokio::test]
async fn who_wrote_a_message_neither_sees_nor_closes_reports_of_it_and_others_see_who_closed_one() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, alice, mut alice_client, epoch) =
        shared_channel(&server, &owner, &mut owner_client, 0).await;
    let role = owner_client
        .submit_change(
            owner.signer(),
            Change::CreateRole(pb::CreateRole {
                name: "Moderators".into(),
                permissions: Permissions::MANAGE_MESSAGES.0,
                ..Default::default()
            }),
        )
        .await;
    owner_client
        .submit_change(
            owner.signer(),
            Change::SetMemberRoles(pb::SetMemberRoles {
                member: alice.id().to_vec(),
                roles: vec![role],
            }),
        )
        .await;
    for (person, client) in [(&owner, &mut owner_client), (&alice, &mut alice_client)] {
        client.ok(set_key(person, &person.device)).await.unwrap();
    }
    let message = alice_client
        .send_text(channel, epoch, vec![1; 32], false, vec![])
        .await
        .unwrap()
        .id;

    // An app that seals a copy to its author all the same: they get none.
    owner_client
        .report(channel, message, &[&owner, &alice])
        .await
        .unwrap();
    let id = owner_client.reports().await[0].id;
    assert!(alice_client.reports().await.is_empty());
    let close = Request::CloseReport(pb::CloseReport { id });
    let err = alice_client.ok(close.clone()).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    // Nor is one taken that would reach nobody else.
    let err = owner_client
        .report(channel, message, &[&alice])
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);

    owner_client.ok(close).await.unwrap();
    assert!(owner_client.reports().await.is_empty());
    let all = async |client: &mut Client| match client
        .request(Request::GetReports(pb::GetReports { closed: true }))
        .await
        .unwrap()
    {
        Reply::Reports(r) => r.reports,
        other => panic!("unexpected reply {other:?}"),
    };
    let closed = all(&mut owner_client).await;
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0].closed_by, owner.id().to_vec());
    assert!(closed[0].closed_at > 0);
    assert!(all(&mut alice_client).await.is_empty());
}

/// Of a message sent sealed the server doesn't know who wrote it: a
/// moderator given no copy of its report, as its author, can't close it.
#[tokio::test]
async fn a_moderator_given_no_copy_of_a_report_cant_close_it() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, alice, mut alice_client, epoch) =
        shared_channel(&server, &owner, &mut owner_client, 0).await;
    let role = Change::CreateRole(pb::CreateRole {
        name: "Moderators".into(),
        permissions: Permissions::MANAGE_MESSAGES.0,
        ..Default::default()
    });
    let role = owner_client.submit_change(owner.signer(), role).await;
    let give = Change::SetMemberRoles(pb::SetMemberRoles {
        member: alice.id().to_vec(),
        roles: vec![role],
    });
    owner_client.submit_change(owner.signer(), give).await;
    let message = alice_client
        .send_text(channel, epoch, vec![1; 32], false, vec![])
        .await
        .unwrap()
        .id;
    sqlx::query("UPDATE messages SET sender_device = '' WHERE id = $1")
        .bind(message as i64)
        .execute(&server.pool)
        .await
        .unwrap();
    owner_client
        .report(channel, message, &[&owner])
        .await
        .unwrap();
    let id = owner_client.reports().await[0].id;
    let close = Request::CloseReport(pb::CloseReport { id });
    let err = alice_client.ok(close).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
}

/// Nobody lists another's device: it has to agree, and with its key alone.
#[tokio::test]
async fn a_member_takes_no_device_of_anothers_for_theirs() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, alice, mut alice_client, epoch) =
        shared_channel(&server, &owner, &mut owner_client, 0).await;
    // Untagged, as every message stored before 0.7 is.
    let old = owner_client
        .place(channel, epoch, Default::default())
        .await
        .unwrap()
        .id;
    let theirs = owner.device.public();
    let consents = [
        // What the owner's device agreed to is the owner's account.
        moose_core::chain::consent(&owner.id(), &owner.device),
        moose_core::chain::consent(&alice.id(), &alice.device),
    ];
    for consent in consents {
        let step = alice.draft(&alice.device, None, |draft| {
            draft.add(&theirs, consent, vec![0; 64], pb::DeviceKind::App)
        });
        let mut account = alice.account();
        account.steps.push(step);
        let entry = alice_client
            .entry(alice.signer(), Change::Account(account))
            .await;
        alice_client.submit(entry).await.unwrap_err();
    }
    let err = alice_client
        .delete(channel, epoch, old, [9; 32])
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    assert!(ids(&server).await.contains(&old));
}
