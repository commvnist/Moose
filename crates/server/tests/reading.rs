//! Messages of the community are read by passes that name nobody, posted with
//! no session: what one lets its holder read, and when it ends.
//!
//! Set MOOSE_TEST_DATABASE_URL as tests/gateway.rs says.

mod common;

use base64::Engine as _;
use common::tokens::*;
use common::*;
use moose_core::encryption::GroupMode;
use moose_core::permissions::Permissions as P;
use pb::set_overwrite::{Subject, Target};

// -- Helpers ----------------------------------------------------------------

async fn change(client: &mut Client, author: &Person, change: Change) -> u64 {
    let entry = client.entry(author.signer(), change).await;
    client.submit(entry).await.unwrap().sequence
}

/// A community whose owner made `channels`, and Bob, who joined it.
struct Scene {
    server: TestServer,
    owner: Person,
    client: Client,
    channels: Vec<u64>,
    bob: Person,
    bobs: Client,
}

async fn scene(channels: usize) -> Scene {
    scene_on(channels, |_| {}).await
}

async fn scene_on(channels: usize, configure: impl FnOnce(&mut Config)) -> Scene {
    let (server, owner, mut client) = founded_with(configure).await;
    let mut made = vec![];
    for n in 0..channels {
        let create = Change::CreateChannel(pb::CreateChannel {
            name: format!("channel {n}"),
            ..Default::default()
        });
        made.push(change(&mut client, &owner, create).await);
    }
    change(&mut client, &owner, invite(b"bob")).await;
    let bob = Person::new();
    let (mut bobs, _) = Client::login(&server, &bob).await;
    change(&mut bobs, &bob, join(&bob, b"bob")).await;
    Scene {
        server,
        owner,
        client,
        channels: made,
        bob,
        bobs,
    }
}

fn set(channel: u64, subject: Subject, allow: P, deny: P) -> Change {
    Change::SetOverwrite(pb::SetOverwrite {
        target: Some(Target::Channel(channel)),
        subject: Some(subject),
        allow: allow.0,
        deny: deny.0,
    })
}

/// `channel` shows everybody less: `deny` of what they may.
fn closed(channel: u64, deny: P) -> Change {
    set(channel, Subject::Role(0), P::NONE, deny)
}

/// A message stored in `channel` that many days ago, and its id.
async fn stored(server: &TestServer, channel: u64, days: u64, more: &str) -> u64 {
    let (columns, values) = more.split_once('=').unwrap_or(("headline", "false"));
    let id: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time,
                               control, {columns})
         SELECT COALESCE(max(id), 0) + 1, 0, $1, '', 1, '\\x01', $2, false, {values} FROM messages
         RETURNING id"
    )))
    .bind(channel as i64)
    .bind((now() - days * 86_400) as i64)
    .fetch_one(&server.pool)
    .await
    .unwrap();
    id as u64
}

fn newest(channel: u64) -> pb::GetHistory {
    pb::GetHistory {
        channel,
        ..Default::default()
    }
}

/// What `pass` reads of what `h` asks for.
async fn read(
    server: &TestServer,
    pass: &pb::TokenPayment,
    h: pb::GetHistory,
) -> Result<pb::Messages, ErrorCode> {
    let ask = pb::GetHistory {
        pass: Some(pass.clone()),
        ..h
    };
    match sealed(server, Request::GetHistory(ask)).await {
        Ok(Reply::Messages(page)) => Ok(page),
        Ok(other) => panic!("unexpected reply {other:?}"),
        Err(e) => Err(code(&e)),
    }
}

fn ids(page: &pb::Messages) -> Vec<u64> {
    page.messages.iter().map(|m| m.id).collect()
}

const STALE: Result<pb::Messages, ErrorCode> = Err(ErrorCode::StaleToken);

// -- Who asks ---------------------------------------------------------------

#[tokio::test]
async fn reading_signed_in_is_refused() {
    let mut scene = scene(1).await;
    let channel = scene.channels[0];
    let pass = pass_for(&mut scene.client, channel).await.unwrap();
    for pass in [None, Some(pass)] {
        let ask = Request::GetHistory(pb::GetHistory {
            pass,
            ..newest(channel)
        });
        let refused = scene.client.ask(ask).await.unwrap_err();
        assert_eq!(code(&refused), ErrorCode::Malformed);
    }
    let ask = Request::GetHistory(newest(channel));
    let refused = sealed(&scene.server, ask).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::Malformed, "nor without a pass");
}

/// What a browser or an app would send along by itself, and a number that
/// counts a device's requests.
#[tokio::test]
async fn nothing_beside_the_pass_says_who_reads() {
    let mut scene = scene(1).await;
    let channel = scene.channels[0];
    stored(&scene.server, channel, 0, "").await;
    let pass = pass_for(&mut scene.bobs, channel).await.unwrap();
    let post = async |request_id, headers: &[(&'static str, &'static str)]| {
        let frame = pb::ClientFrame {
            request_id,
            space: 0,
            request: Some(Request::GetHistory(pb::GetHistory {
                pass: Some(pass.clone()),
                ..newest(channel)
            })),
        };
        let url = format!("http://{}/v1/sealed", scene.server.addr);
        let mut post = reqwest::Client::new().post(url).body(frame.encode_to_vec());
        for (name, value) in headers {
            post = post.header(*name, *value);
        }
        let answer = post.send().await.unwrap();
        assert!(answer.headers().get("set-cookie").is_none());
        answer.bytes().await.unwrap()
    };
    let plain = post(0, &[]).await;
    let frame = pb::ServerFrame::decode(plain.clone()).unwrap();
    let Some(Frame::Response(response)) = frame.frame else {
        panic!("unexpected frame {frame:?}");
    };
    assert!(matches!(response.result, Some(Reply::Messages(m)) if m.messages.len() == 1));
    let named = [("cookie", "session=bob"), ("authorization", "Bearer bob")];
    assert_eq!(post(0, &named).await, plain);

    let frame = pb::ServerFrame::decode(post(7, &[]).await).unwrap();
    let Some(Frame::Response(response)) = frame.frame else {
        panic!("unexpected frame {frame:?}");
    };
    assert!(matches!(response.result, Some(Reply::Error(e)) if e.code() == ErrorCode::Malformed));
}

// -- What a pass covers -----------------------------------------------------

/// Channels with the same readers are read with one pass, whichever of them it
/// was asked for.
#[tokio::test]
async fn one_pass_reads_every_channel_of_its_group() {
    let mut scene = scene(3).await;
    let pass = pass_for(&mut scene.bobs, scene.channels[0]).await.unwrap();
    for &channel in &scene.channels {
        let id = stored(&scene.server, channel, 40, "").await;
        let page = read(&scene.server, &pass, newest(channel)).await.unwrap();
        assert_eq!(ids(&page), [id]);
        assert!(!page.recent_only);
    }
    assert_eq!(read(&scene.server, &pass, newest(9_999)).await, STALE);
}

#[tokio::test]
async fn pass_of_another_group_reads_nothing() {
    let mut scene = scene(2).await;
    let [general, private] = scene.channels[..] else {
        unreachable!()
    };
    change(
        &mut scene.client,
        &scene.owner,
        closed(private, P::VIEW_CHANNEL),
    )
    .await;
    let id = stored(&scene.server, private, 0, "").await;
    for class in [Class::Read, Class::ReadOlder] {
        // Nobody is given one for what they may not read.
        assert!(
            pass_of_class(&mut scene.bobs, class, private)
                .await
                .is_none()
        );
        let bobs = pass_of_class(&mut scene.bobs, class, general)
            .await
            .unwrap();
        let owners = pass_of_class(&mut scene.client, class, general)
            .await
            .unwrap();
        for pass in [&bobs, &owners] {
            assert!(read(&scene.server, pass, newest(general)).await.is_ok());
            assert_eq!(read(&scene.server, pass, newest(private)).await, STALE);
            // Nor one that says it is for the other.
            let said = pb::TokenPayment {
                channel: private,
                ..pass.clone()
            };
            let refused = read(&scene.server, &said, newest(private)).await;
            assert_eq!(refused, Err(ErrorCode::NotPermitted));
        }
        let own = pass_of_class(&mut scene.client, class, private)
            .await
            .unwrap();
        let page = read(&scene.server, &own, newest(private)).await.unwrap();
        assert_eq!(ids(&page), [id]);
    }
}

/// By no way of asking: older pages, ids, threads, pins, posts, headlines and
/// the list of what was deleted.
#[tokio::test]
async fn pass_without_older_reads_no_history() {
    let mut scene = scene(2).await;
    let [general, open] = scene.channels[..] else {
        unreachable!()
    };
    let hides = closed(general, P::READ_MESSAGE_HISTORY);
    change(&mut scene.client, &scene.owner, hides).await;
    let server = &scene.server;
    let old = stored(server, general, 40, "").await;
    for more in [
        format!("thread={old}"),
        format!("thread, headline={old}, true"),
        "pins=true".into(),
        "deletes='\\x01'".into(),
    ] {
        stored(server, general, 40, &more).await;
    }
    let new = stored(server, general, 1, "").await;
    let deleted = stored(server, general, 1, "deletes='\\x01'").await;

    let ways = [
        newest(general),
        pb::GetHistory {
            before: new,
            ..newest(general)
        },
        pb::GetHistory {
            ids: vec![old],
            ..newest(general)
        },
        pb::GetHistory {
            thread: old,
            ..newest(general)
        },
        pb::GetHistory {
            pins: true,
            ..newest(general)
        },
        pb::GetHistory {
            deletions: true,
            ..newest(general)
        },
        pb::GetHistory {
            by_activity: true,
            ..newest(general)
        },
        pb::GetHistory {
            headlines_of: vec![old],
            ..newest(general)
        },
    ];
    assert!(
        pass_of_class(&mut scene.bobs, Class::ReadOlder, general)
            .await
            .is_none()
    );
    let recent = pass_of_class(&mut scene.bobs, Class::Read, general)
        .await
        .unwrap();
    let all = pass_of_class(&mut scene.client, Class::ReadOlder, general)
        .await
        .unwrap();
    for way in ways {
        let page = read(server, &recent, way.clone()).await.unwrap();
        assert!(page.recent_only, "{way:?}");
        let seen = ids(&page);
        let within = seen.iter().all(|id| [new, deleted].contains(id));
        assert!(within, "{way:?} gives {seen:?}");
        let page = read(server, &all, way.clone()).await.unwrap();
        let old = ids(&page).iter().any(|id| *id < new);
        assert!(old && !page.recent_only, "{way:?}");
    }
    // Not by saying that it is for more, nor by one for a channel that the
    // same people read, and its history too.
    let said = pb::TokenPayment {
        older: true,
        ..recent
    };
    let refused = read(server, &said, newest(general)).await;
    assert_eq!(refused, Err(ErrorCode::NotPermitted));
    let opens = pass_of_class(&mut scene.bobs, Class::ReadOlder, open)
        .await
        .unwrap();
    assert!(read(server, &opens, newest(open)).await.is_ok());
    assert_eq!(read(server, &opens, newest(general)).await, STALE);
}

// -- Key links --------------------------------------------------------------

fn link(channel: u64, to: u64, fill: u8) -> pb::KeyLink {
    pb::KeyLink {
        channel,
        from_epoch: to - 1,
        to_epoch: to,
        sealed: vec![fill; 72],
    }
}

/// The links of `channel` that `pass` reads, by where they lead from and what
/// they hold.
async fn links(
    server: &TestServer,
    pass: &pb::TokenPayment,
    (channel, through, above): (u64, u64, u64),
    limit: u32,
) -> Result<(Vec<(u64, u8)>, bool), ErrorCode> {
    let ask = pb::GetKeyLinks {
        channel,
        through,
        above,
        limit,
        pass: Some(pass.clone()),
        look: false,
    };
    match sealed(server, Request::GetKeyLinks(ask)).await {
        Ok(Reply::KeyLinks(came)) => {
            let each = came.links.iter().map(|l| (l.to_epoch, l.sealed[0]));
            Ok((each.collect(), came.more))
        }
        Ok(other) => panic!("unexpected reply {other:?}"),
        Err(e) => Err(code(&e)),
    }
}

/// A commit's links are there as soon as it is, go with it to who takes it,
/// and are read by the pass for older messages alone. One account has one
/// place at each step, and nobody puts one where the channel never was.
#[tokio::test]
async fn links_go_with_the_commit() {
    let each_its_own = |c: &mut Config| c.group_mode = GroupMode::PerChannel;
    let mut scene = scene_on(2, each_its_own).await;
    let [general, hides] = scene.channels[..] else {
        unreachable!()
    };
    let server = &scene.server;
    let hidden = closed(hides, P::READ_MESSAGE_HISTORY);
    change(&mut scene.client, &scene.owner, hidden).await;
    let me = device(&scene.owner);
    for channel in [general, hides] {
        let entries = scene.client.entries().await.unwrap();
        let readers = readers_at(&entries, channel, entries.len() as u64 - 1);
        let founding = readers_at(&entries, channel, 0).head;
        let mut group = me.create_group(channel, 0, founding).unwrap();
        for epoch in 0..3 {
            let commit = me.reconcile(&mut group, &readers, &|_| None, true);
            let commit = commit.unwrap().unwrap();
            let submit = pb::SubmitCommit {
                channel,
                epoch,
                commit: commit.commit,
                head_sequence: readers.head.sequence,
                // One that leads nowhere is left out, and the commit stands.
                links: vec![link(channel, 90, 9), link(channel, epoch + 1, 1)],
                ..Default::default()
            };
            scene
                .client
                .request(Request::SubmitCommit(submit))
                .await
                .unwrap();
            group.merge_own_commit(&me).unwrap();
        }
    }
    let older = pass_of_class(&mut scene.bobs, Class::ReadOlder, general);
    let older = older.await.unwrap();
    let all = async |channel| links(server, &older, (channel, 9, 0), 0).await;
    assert_eq!(
        all(general).await,
        Ok((vec![(3, 1), (2, 1), (1, 1)], false))
    );
    let some = links(server, &older, (general, 3, 1), 1).await;
    assert_eq!(some, Ok((vec![(3, 1)], true)));

    // Not without the right, whatever pass is shown.
    assert_eq!(all(hides).await, Err(ErrorCode::StaleToken));
    let recent = pass_of_class(&mut scene.bobs, Class::Read, hides);
    let recent = recent.await.unwrap();
    let refused = links(server, &recent, (hides, 9, 0), 0).await;
    assert_eq!(refused, Err(ErrorCode::NotPermitted));
    let commits = async |client: &mut Client, channel| {
        let all = pb::GetCommits {
            channel,
            ..Default::default()
        };
        let Ok(Reply::Commits(page)) = client.request(Request::GetCommits(all)).await else {
            panic!("no commits");
        };
        let each = page.commits.iter().map(|c| c.links.len());
        each.collect::<Vec<_>>()
    };
    assert_eq!(commits(&mut scene.bobs, general).await, [1, 1, 1]);
    assert_eq!(commits(&mut scene.bobs, hides).await, [0, 0, 0]);
    assert_eq!(commits(&mut scene.client, hides).await, [1, 1, 1]);

    let put = async |client: &mut Client, links: Vec<pb::KeyLink>| {
        let put = Request::PutKeyLinks(pb::PutKeyLinks { links });
        client.request(put).await.map_err(|e| code(&e)).map(|_| ())
    };
    let bobs = &mut scene.bobs;
    for fill in [2, 3] {
        let links = vec![link(general, 2, fill), link(general, 4, fill)];
        assert_eq!(put(bobs, links).await, Ok(()));
    }
    let refused = put(bobs, vec![link(hides, 2, 2)]).await;
    assert_eq!(refused, Err(ErrorCode::NotPermitted));
    let mixed = vec![link(general, 2, 2), link(hides, 2, 2)];
    assert_eq!(put(bobs, mixed).await, Err(ErrorCode::Malformed));
    let (mut stand, _) = all(general).await.unwrap();
    stand.sort_unstable();
    assert_eq!(stand, [(1, 1), (2, 1), (2, 2), (3, 1)]);

    // Signed in they are only looked at, by whoever may read them.
    for (who, channel, look, came) in [
        (true, general, true, Ok(4)),
        (false, hides, true, Err(ErrorCode::NotPermitted)),
        (true, general, false, Err(ErrorCode::Malformed)),
    ] {
        let client = if who {
            &mut scene.client
        } else {
            &mut scene.bobs
        };
        let ask = pb::GetKeyLinks {
            channel,
            through: 9,
            look,
            ..Default::default()
        };
        let given = match client.request(Request::GetKeyLinks(ask)).await {
            Ok(Reply::KeyLinks(given)) => Ok(given.links.len()),
            Ok(other) => panic!("unexpected reply {other:?}"),
            Err(e) => Err(code(&e)),
        };
        assert_eq!(given, came);
    }
}

/// However many accounts put false links at a step at the same moment, no more
/// stand there than have places, and one from who runs the channel is there and
/// is given first.
#[tokio::test]
async fn a_step_has_places_kept_for_who_manages_the_channel() {
    let mut scene = scene(1).await;
    let (channel, space) = (scene.channels[0], 0_i64);
    let group: i64 = sqlx::query_scalar(
        "INSERT INTO groups (space, channel, epoch, head_sequence, start_epoch)
         VALUES ($1, $2, 9, 0, 0) RETURNING channel",
    )
    .bind(space)
    .bind(1_i64 << 40)
    .fetch_one(&scene.server.pool)
    .await
    .unwrap();
    // Three runs in it, of which the first two are over: from step 7 on the
    // server counts on from further up than the last one was.
    for (start, last) in [(0_i64, Some(4_i64)), (5, Some(5)), (7, None)] {
        sqlx::query(
            "INSERT INTO group_segments
                 (space, channel, channel_start, group_name, group_start, last_epoch)
             VALUES ($1, $2, $3, $4, $3, $5)",
        )
        .bind(space)
        .bind(channel as i64)
        .bind(start)
        .bind(group)
        .bind(last)
        .execute(&scene.server.pool)
        .await
        .unwrap();
    }
    let mut others = Vec::new();
    for n in 0..6_u8 {
        change(&mut scene.client, &scene.owner, invite(&[b'x', n])).await;
        let who = Person::new();
        let (mut client, _) = Client::login(&scene.server, &who).await;
        change(&mut client, &who, join(&who, &[b'x', n])).await;
        others.push(client);
    }
    let put = async |client: &mut Client, links: Vec<pb::KeyLink>| {
        let put = Request::PutKeyLinks(pb::PutKeyLinks { links });
        match client.request(put).await {
            Ok(Reply::KeyLinksPut(put)) => put.misled,
            other => panic!("unexpected {other:?}"),
        }
    };
    let falses = others
        .iter_mut()
        .map(|who| put(who, vec![link(channel, 5, 7)]));
    futures_util::future::join_all(falses).await;
    let pass = pass_of_class(&mut scene.bobs, Class::ReadOlder, channel);
    let pass = pass.await.unwrap();
    let at = async |to: u64| links(&scene.server, &pass, (channel, to, to - 1), 0).await;
    let four = vec![(5, 7); 4];
    assert_eq!(at(5).await, Ok((four.clone(), false)));
    put(&mut scene.client, vec![link(channel, 5, 1)]).await;
    assert_eq!(at(5).await, Ok(([vec![(5, 1)], four].concat(), false)));

    // One that jumps leads from the first step of a run, and none from or to a
    // step that never was.
    let jump = |from_epoch, to| pb::KeyLink {
        from_epoch,
        ..link(channel, to, 3)
    };
    let given = vec![jump(1, 4), jump(5, 6), jump(3, 7), jump(7, 8)];
    assert_eq!(put(&mut scene.client, given).await, [4, 6]);
    for (to, stand) in [
        (4, vec![]),
        (6, vec![]),
        (7, vec![(7, 3)]),
        (8, vec![(8, 3)]),
    ] {
        assert_eq!(at(to).await, Ok((stand, false)));
    }
}

// -- When one ends ----------------------------------------------------------

#[tokio::test]
async fn pass_ends_with_ban() {
    let mut scene = scene(1).await;
    let channel = scene.channels[0];
    let bobs = pass_for(&mut scene.bobs, channel).await.unwrap();
    let owners = pass_for(&mut scene.client, channel).await.unwrap();
    assert!(read(&scene.server, &bobs, newest(channel)).await.is_ok());
    let ban = Change::Ban(pb::Ban {
        member: scene.bob.id().to_vec(),
        ..Default::default()
    });
    change(&mut scene.client, &scene.owner, ban).await;
    // Everybody's do, and who is still here gets another.
    for pass in [&bobs, &owners] {
        assert_eq!(read(&scene.server, pass, newest(channel)).await, STALE);
    }
    let next = pass_for(&mut scene.client, channel).await.unwrap();
    assert!(read(&scene.server, &next, newest(channel)).await.is_ok());
}

#[tokio::test]
async fn a_pass_ends_with_the_role_that_it_came_from() {
    let mut scene = scene(1).await;
    let channel = scene.channels[0];
    let role = change(
        &mut scene.client,
        &scene.owner,
        Change::CreateRole(pb::CreateRole {
            name: "readers".into(),
            ..Default::default()
        }),
    )
    .await;
    let roles = |roles| {
        Change::SetMemberRoles(pb::SetMemberRoles {
            member: scene.bob.id().to_vec(),
            roles,
        })
    };
    let reads = set(channel, Subject::Role(role), P::VIEW_CHANNEL, P::NONE);
    for entry in [closed(channel, P::VIEW_CHANNEL), reads, roles(vec![role])] {
        change(&mut scene.client, &scene.owner, entry).await;
    }
    let pass = pass_for(&mut scene.bobs, channel).await.unwrap();
    assert!(read(&scene.server, &pass, newest(channel)).await.is_ok());
    change(&mut scene.client, &scene.owner, roles(vec![])).await;
    assert_eq!(read(&scene.server, &pass, newest(channel)).await, STALE);
    let refused = pass_for(&mut scene.bobs, channel).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted);
}

#[tokio::test]
async fn a_pass_ends_with_the_device_that_got_it() {
    let mut scene = scene(1).await;
    let channel = scene.channels[0];
    let phone = scene.owner.another_device();
    let steps = scene.owner.steps();
    change(&mut scene.client, &scene.owner, steps).await;
    let (mut phones, _) = Client::login(&scene.server, &phone).await;
    let pass = pass_for(&mut phones, channel).await.unwrap();
    assert!(read(&scene.server, &pass, newest(channel)).await.is_ok());
    scene.owner.remove(&phone.device.public());
    let steps = scene.owner.steps();
    change(&mut scene.client, &scene.owner, steps).await;
    assert_eq!(read(&scene.server, &pass, newest(channel)).await, STALE);
}

/// A bot is let into one of two channels, which takes nothing from anybody and
/// so ends no pass: it is for the other channel alone from then.
#[tokio::test]
async fn channel_that_left_the_group_is_closed() {
    let mut scene = scene_on(2, |c| c.bots = true).await;
    let [first, second] = scene.channels[..] else {
        unreachable!()
    };
    let pass = pass_for(&mut scene.client, first).await.unwrap();
    assert!(read(&scene.server, &pass, newest(second)).await.is_ok());
    let bot = Person::bot();
    let steps = bot.state.signed();
    let card = moose_core::community::sign_card(&bot.device, steps, "Weather", [7; 32], &[]);
    let add = Change::AddBot(pb::AddBot {
        card: Some(card),
        grants: vec![pb::ChannelGrant {
            channel: second,
            permissions: P::VIEW_CHANNEL.0,
        }],
    });
    change(&mut scene.client, &scene.owner, add).await;
    assert_eq!(read(&scene.server, &pass, newest(second)).await, STALE);
    assert!(read(&scene.server, &pass, newest(first)).await.is_ok());

    // The bot reads by passes of its own, and only where it was let in.
    let (mut bots, _) = Client::login(&scene.server, &bot).await;
    let own = pass_for(&mut bots, second).await.unwrap();
    assert!(!own.older, "it wasn't given the history");
    assert!(read(&scene.server, &own, newest(second)).await.is_ok());
    assert_eq!(read(&scene.server, &own, newest(first)).await, STALE);
    let refused = pass_for(&mut bots, first).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted);
}

// -- How much one gives -----------------------------------------------------

/// Messages and files count to the same pass. It is good on any device that
/// has it, all together for no more, and also over a restart.
#[tokio::test]
async fn a_pass_reads_no_more_than_it_is_good_for() {
    let mut scene = scene(1).await;
    let channel = scene.channels[0];
    let id = stored(&scene.server, channel, 0, "").await;
    let pass = pass_of_class(&mut scene.bobs, Class::Read, channel)
        .await
        .unwrap();
    let page = read(&scene.server, &pass, newest(channel)).await.unwrap();
    let used = async |server: &TestServer| -> i64 {
        sqlx::query_scalar("SELECT used FROM read_passes")
            .fetch_one(&server.pool)
            .await
            .unwrap()
    };
    assert_eq!(used(&scene.server).await, page.encoded_len() as i64);
    let blob = common::files::stored(&scene.server, 0, b"a picture").await;
    let shown = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(pass.encode_to_vec());
    let file = common::files::read(&scene.server, &blob, Some(&shown), 0).await;
    assert_eq!(file, (200, b"a picture".to_vec()));
    assert_eq!(used(&scene.server).await, page.encoded_len() as i64 + 9);

    // All but one byte of what it is good for.
    sqlx::query("UPDATE read_passes SET used = (1::bigint << 30) - 1")
        .execute(&scene.server.pool)
        .await
        .unwrap();
    let server = scene.server.restart().await;
    let at_once = (0..6).map(|_| read(&server, &pass, newest(channel)));
    let got = futures_util::future::join_all(at_once).await;
    assert_eq!(got.iter().filter(|page| page.is_ok()).count(), 1);
    assert!(got.iter().all(|page| page.is_ok() || *page == STALE));
    let (mut bobs, _) = Client::login(&server, &scene.bob).await;
    let next = pass_of_class(&mut bobs, Class::Read, channel)
        .await
        .unwrap();
    let page = read(&server, &next, newest(channel)).await.unwrap();
    assert!(ids(&page).contains(&id), "where it was");
}

#[tokio::test]
async fn one_pass_asks_only_so_often() {
    let mut scene = scene(1).await;
    let channel = scene.channels[0];
    let pass = pass_for(&mut scene.bobs, channel).await.unwrap();
    let at_once = (0..100).map(|_| read(&scene.server, &pass, newest(channel)));
    let got = futures_util::future::join_all(at_once).await;
    let taken = got.iter().filter(|page| page.is_ok()).count();
    assert!((60..100).contains(&taken), "{taken}");
    let slowed = |page: &Result<_, _>| page.is_ok() || *page == Err(ErrorCode::RateLimited);
    assert!(got.iter().all(slowed));
    // Another's isn't held up by it.
    let other = pass_for(&mut scene.client, channel).await.unwrap();
    assert!(read(&scene.server, &other, newest(channel)).await.is_ok());
}
