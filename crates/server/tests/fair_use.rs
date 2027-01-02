//! The limits by number: how many texts a member sends and how many people
//! they wake in an hour, sealed and signed in alike.
//!
//! Set MOOSE_TEST_DATABASE_URL as tests/gateway.rs says.

mod common;

use common::*;
use moose_core::permissions::Permissions;
use moose_core::tokens::{Blinded, Class, Token};

// -- Helpers ----------------------------------------------------------------

async fn change(client: &mut Client, author: Signer<'_>, change: Change) -> u64 {
    let entry = client.entry(author, change).await;
    client.submit(entry).await.unwrap().sequence
}

async fn text_channel(client: &mut Client, owner: &Person) -> u64 {
    let create = Change::CreateChannel(pb::CreateChannel {
        name: "general".into(),
        ..Default::default()
    });
    change(client, owner.signer(), create).await
}

/// Somebody who joins now, signed in.
async fn newcomer(server: &TestServer, owner: &Person, client: &mut Client) -> (Person, Client) {
    change(client, owner.signer(), invite(b"welcome")).await;
    let person = Person::new();
    let (mut theirs, _) = Client::login(server, &person).await;
    let entry = theirs
        .entry(person.signer(), join(&person, b"welcome"))
        .await;
    theirs.submit(entry).await.unwrap();
    (person, theirs)
}

/// Fetches `count` tokens of `class` for `channel`: those issued, which is
/// all or none, and what pays with them.
async fn fetch(
    client: &mut Client,
    class: Class,
    channel: u64,
    count: usize,
) -> (pb::SendTokens, Vec<Token>) {
    let blinded = Blinded::new(count);
    let reply = client
        .request(Request::GetSendTokens(pb::GetSendTokens {
            batches: vec![pb::TokenBatch {
                class: class.to_u32(),
                channel,
                blinded: blinded.blinded.clone(),
            }],
            places: vec![],
        }))
        .await
        .unwrap();
    let Reply::SendTokens(answer) = reply else {
        panic!("unexpected reply {reply:?}");
    };
    let issued = &answer.batches[0];
    if issued.evaluated.is_empty() {
        return (answer, vec![]);
    }
    let key: [u8; 32] = answer.key.as_slice().try_into().unwrap();
    let after = (answer.rights, answer.ended);
    let info = moose_core::tokens::info(client.space, class, channel, after, answer.period);
    let tokens = blinded
        .finish(&key, &info, &issued.evaluated, &issued.proof)
        .unwrap();
    (answer, tokens)
}

/// How many tokens came of `count` asked for.
async fn issued(client: &mut Client, class: Class, channel: u64, count: usize) -> usize {
    fetch(client, class, channel, count).await.1.len()
}

/// Takes all of a new member's allowance of SEND tokens but `left` units:
/// the four free ones of the hour and the rest of 200.
async fn spend_new_allowance(client: &mut Client, channel: u64, left: usize) {
    for count in [64, 64, 64, 12 - left].into_iter().filter(|n| *n > 0) {
        assert_eq!(issued(client, Class::Send, channel, count).await, count);
    }
}

fn payment(answer: &pb::SendTokens, tokens: &[Token]) -> pb::TokenPayment {
    pb::TokenPayment {
        rights: answer.rights,
        ended: answer.ended,
        period: answer.period,
        tokens: tokens
            .iter()
            .map(|t| pb::SendToken {
                input: t.input.to_vec(),
                output: t.output.clone(),
            })
            .collect(),
        channel: 0,
        older: false,
    }
}

/// Posts `message` to `/v1/sealed` with no session.
async fn sealed(server: &TestServer, message: pb::SendMessage) -> Result<Reply, pb::Error> {
    let frame = pb::ClientFrame {
        request_id: 0,
        space: 0,
        request: Some(Request::SendMessage(message)),
    };
    let response = reqwest::Client::new()
        .post(format!("http://{}/v1/sealed", server.addr))
        .body(frame.encode_to_vec())
        .send()
        .await
        .unwrap();
    let frame = pb::ServerFrame::decode(response.bytes().await.unwrap()).unwrap();
    let Some(Frame::Response(r)) = frame.frame else {
        panic!("unexpected frame {frame:?}");
    };
    match r.result.unwrap() {
        Reply::Error(e) => Err(e),
        other => Ok(other),
    }
}

/// A placeholder text of `bytes`.
fn of(channel: u64, epoch: u64, bytes: usize) -> pb::SendMessage {
    pb::SendMessage {
        channel,
        epoch,
        envelope: vec![9; bytes],
        ..Default::default()
    }
}

async fn send(client: &mut Client, message: pb::SendMessage) -> Result<u64, pb::Error> {
    let reply = client.request(Request::SendMessage(message)).await;
    reply.map(|r| match r {
        Reply::MessageAccepted(m) => m.id,
        other => panic!("unexpected reply {other:?}"),
    })
}

fn waits_for_allowance(refused: &pb::Error, most_ms: u32) {
    assert_eq!(code(refused), ErrorCode::RateLimited, "{refused:?}");
    assert!(
        refused
            .message
            .starts_with("You're sending a lot. Your message goes "),
        "{refused:?}"
    );
    assert!((1..=most_ms).contains(&refused.wait_ms), "{refused:?}");
    assert_eq!(refused.slow_mode_seconds, 0);
}

/// Nothing is left of either allowance of texts of `member` in `space`.
async fn drain(server: &TestServer, space: u64, member: &PublicKey) {
    sqlx::query(
        "INSERT INTO allowances (member, space, what, full_at)
         SELECT $1, $2, what, now() + interval '1 hour' FROM unnest(ARRAY[1, 2]::smallint[]) what
         ON CONFLICT (member, space, what) DO UPDATE SET full_at = EXCLUDED.full_at",
    )
    .bind(moose_server::counted_as(member.as_bytes()))
    .bind(space as i64)
    .execute(&server.app.pool)
    .await
    .unwrap();
}

// -- Tests ------------------------------------------------------------------

#[tokio::test]
async fn the_601st_unit_of_an_hour_waits_and_is_then_taken() {
    let (server, owner, mut client) = founded().await;
    let channel = text_channel(&mut client, &owner).await;
    let epoch = start_group(&mut client, &owner, channel).await;
    let started = std::time::Instant::now();
    // 600 units, 15 in each.
    for _ in 0..40 {
        send(&mut client, of(channel, epoch, 15 * 4096))
            .await
            .unwrap();
    }
    // A unit comes back every 6 seconds, which a slow machine may see.
    let mut more = 0;
    let refused = loop {
        match send(&mut client, of(channel, epoch, 1)).await {
            Ok(_) => more += 1,
            Err(e) => break e,
        }
        assert!(more <= started.elapsed().as_secs() / 6 + 1, "{more} more");
    };
    waits_for_allowance(&refused, 6_000);
    tokio::time::sleep(Duration::from_millis(refused.wait_ms.into())).await;
    send(&mut client, of(channel, epoch, 1)).await.unwrap();
    drop(server);
}

#[tokio::test]
async fn sealed_and_signed_texts_share_one_allowance() {
    let (server, owner, mut client) = founded().await;
    let channel = text_channel(&mut client, &owner).await;
    let (_alice, mut theirs) = newcomer(&server, &owner, &mut client).await;
    let epoch = start_group(&mut client, &owner, channel).await;
    spend_new_allowance(&mut theirs, channel, 12).await;
    send(&mut theirs, of(channel, epoch, 12 * 4096))
        .await
        .unwrap();
    let refused = send(&mut theirs, of(channel, epoch, 1)).await.unwrap_err();
    waits_for_allowance(&refused, 18_000);
    assert_eq!(issued(&mut theirs, Class::Send, channel, 1).await, 0);
}

#[tokio::test]
async fn a_new_member_has_200_and_a_role_lifts_it() {
    let (server, owner, mut client) = founded().await;
    let channel = text_channel(&mut client, &owner).await;
    let (alice, mut theirs) = newcomer(&server, &owner, &mut client).await;
    spend_new_allowance(&mut theirs, channel, 0).await;
    assert_eq!(issued(&mut theirs, Class::Send, channel, 1).await, 0);
    let role = Change::CreateRole(pb::CreateRole {
        name: "Regulars".into(),
        permissions: Permissions::SEND_MESSAGES.0,
        ..Default::default()
    });
    let role = change(&mut client, owner.signer(), role).await;
    let give = Change::SetMemberRoles(pb::SetMemberRoles {
        member: alice.id().to_vec(),
        roles: vec![role],
    });
    change(&mut client, owner.signer(), give).await;
    assert_eq!(issued(&mut theirs, Class::Send, channel, 64).await, 64);
}

/// A joiner dates their own entry, so it counts from when it was stored too.
#[tokio::test]
async fn a_backdated_join_is_still_new() {
    let pool = fresh_database().await;
    let then = now() - 2 * 24 * 3600;
    let (owner, alice) = (Person::at(then), Person::at(then));
    let changes = [
        Change::Found(pb::Found {
            sealed_own_name: sealed_name(),
            name: "Friends".into(),
            steps: owner.state.signed(),
            ..Default::default()
        }),
        Change::CreateChannel(pb::CreateChannel {
            name: "general".into(),
            ..Default::default()
        }),
        invite(b"welcome"),
        join(&alice, b"welcome"),
    ];
    let mut previous = None;
    for (sequence, change) in changes.into_iter().enumerate() {
        let author = if sequence == 3 { &alice } else { &owner };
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

    let server = TestServer::start_on(pool).await;
    let (mut theirs, _) = Client::login(&server, &alice).await;
    spend_new_allowance(&mut theirs, channel, 0).await;
    assert_eq!(issued(&mut theirs, Class::Send, channel, 1).await, 0);

    // Stored two days ago too: no longer new.
    sqlx::query(
        "UPDATE governance_log SET appended_at = now() - interval '2 days' WHERE sequence = 3",
    )
    .execute(&server.pool)
    .await
    .unwrap();
    let server = server.restart().await;
    let (mut theirs, _) = Client::login(&server, &alice).await;
    for _ in 0..4 {
        assert_eq!(issued(&mut theirs, Class::Send, channel, 64).await, 64);
    }
}

#[tokio::test]
async fn a_headline_pays_five_tokens_and_with_one_is_refused() {
    let (server, owner, mut client) = founded().await;
    let channel = text_channel(&mut client, &owner).await;
    let epoch = start_group(&mut client, &owner, channel).await;
    let root = send(&mut client, of(channel, epoch, 32)).await.unwrap();
    let (answer, tokens) = fetch(&mut client, Class::Send, channel, 6).await;
    let headline = |paid: &[Token]| pb::SendMessage {
        thread: root,
        headline: true,
        send_id: vec![1; 16],
        payment: Some(payment(&answer, paid)),
        ..of(channel, epoch, 32)
    };
    let refused = sealed(&server, headline(&tokens[..1])).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::Malformed);
    sealed(&server, headline(&tokens[1..6])).await.unwrap();
    let spent: i64 = sqlx::query_scalar("SELECT count(*) FROM spent_tokens")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(spent, 5);

    // Nothing that costs no units is taken as a headline.
    let control = pb::SendMessage {
        thread: root,
        headline: true,
        control: true,
        ..of(channel, epoch, 32)
    };
    let refused = send(&mut client, control).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::Malformed);
}

#[tokio::test]
async fn a_new_member_gets_five_mention_tokens() {
    let (server, owner, mut client) = founded().await;
    let channel = text_channel(&mut client, &owner).await;
    let (_alice, mut theirs) = newcomer(&server, &owner, &mut client).await;
    // Four free of each period, then five.
    assert_eq!(issued(&mut theirs, Class::Mention, 0, 4).await, 4);
    // More than that at once is no way to more.
    assert_eq!(issued(&mut theirs, Class::Mention, 0, 64).await, 0);
    assert_eq!(issued(&mut theirs, Class::Mention, 0, 5).await, 5);
    assert_eq!(issued(&mut theirs, Class::Mention, 0, 1).await, 0);

    // The owner has thirty, which both kinds of mention come from.
    assert_eq!(issued(&mut client, Class::Mention, 0, 4).await, 4);
    assert_eq!(issued(&mut client, Class::MentionAll, channel, 4).await, 4);
    assert_eq!(issued(&mut client, Class::Mention, 0, 30).await, 30);
    assert_eq!(issued(&mut client, Class::MentionAll, channel, 1).await, 0);
}

#[tokio::test]
async fn bots_deletions_and_conversations_cost_nothing() {
    let (server, owner, mut client) = founded_with(|c| c.bots = true).await;
    let channel = text_channel(&mut client, &owner).await;
    let bot = Person::bot();
    let steps = bot.state.signed();
    let card = moose_core::community::sign_card(&bot.device, steps, "Weather", [7; 32], &[]);
    let grant = Permissions::VIEW_CHANNEL
        .union(Permissions::SEND_MESSAGES)
        .union(Permissions::READ_MESSAGE_HISTORY);
    let add = Change::AddBot(pb::AddBot {
        card: Some(card),
        grants: vec![pb::ChannelGrant {
            channel,
            permissions: grant.0,
        }],
    });
    change(&mut client, owner.signer(), add).await;
    let epoch = start_group(&mut client, &owner, channel).await;

    // A bot with nothing left of either allowance still writes.
    let (mut at_bot, ready) = Client::try_login(&server, &bot).await;
    ready.unwrap();
    drain(&server, 0, &bot.id()).await;
    send(&mut at_bot, of(channel, epoch, 32)).await.unwrap();

    // So does a member who takes something back, or tells of keys.
    let secret = [5; 32];
    let mine = pb::SendMessage {
        delete_tag: moose_core::deletion::tag(&secret).to_vec(),
        ..of(channel, epoch, 32)
    };
    let id = send(&mut client, mine).await.unwrap();
    drain(&server, 0, &owner.id()).await;
    let refused = send(&mut client, of(channel, epoch, 32)).await.unwrap_err();
    waits_for_allowance(&refused, 18_000);
    let control = pb::SendMessage {
        control: true,
        ..of(channel, epoch, 32)
    };
    send(&mut client, control).await.unwrap();
    let deletion = || pb::SendMessage {
        deletes: vec![pb::Deletion {
            id,
            secret: secret.to_vec(),
        }],
        ..of(channel, epoch, 32)
    };
    send(&mut client, deletion()).await.unwrap();
    // One that takes nothing back is stored as a text is, and counts.
    let refused = send(&mut client, deletion()).await.unwrap_err();
    waits_for_allowance(&refused, 18_000);

    // A conversation has no such limit.
    make_home_account(&server, &owner, "owner").await;
    let (mut busy, _) = Client::login(&server, &owner).await;
    let space = busy.create_space(pb::SpaceKind::Group).await.unwrap();
    busy.open_space(space).await.unwrap();
    busy.submit(found_conversation(&owner, pb::SpaceKind::Group))
        .await
        .unwrap();
    let chat = text_channel(&mut busy, &owner).await;
    let epoch = start_group(&mut busy, &owner, chat).await;
    drain(&server, space, &owner.id()).await;
    send(&mut busy, of(chat, epoch, 32)).await.unwrap();
}
