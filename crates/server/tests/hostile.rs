//! A modified app tries to get past what the server decides. It knows all a
//! member's app knows, keeps what it was ever given, asks as often and as
//! many times at once as it likes, and brings accounts of its own.
//!
//! Set MOOSE_TEST_DATABASE_URL as tests/gateway.rs says.

mod common;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use common::tokens::*;
use common::*;
use moose_core::permissions::Permissions;
use moose_core::tokens::Token;
use moose_server::requests_table::{self, Who};

// -- Helpers ----------------------------------------------------------------

async fn change(client: &mut Client, author: &Person, change: Change) -> Result<u64, pb::Error> {
    let entry = client.entry(&author.identity, change).await;
    client.submit(entry).await.map(|accepted| accepted.sequence)
}

async fn text_channel(client: &mut Client, owner: &Person) -> u64 {
    let create = Change::CreateChannel(pb::CreateChannel {
        name: "general".into(),
        ..Default::default()
    });
    change(client, owner, create).await.unwrap()
}

/// Somebody who joined by `code`, signed in.
async fn joined(server: &TestServer, code: &[u8]) -> Result<(Person, Client), pb::Error> {
    let person = Person::new();
    // From a network of their own, as so many at once from one are refused.
    let [a, b, c] = moose_server::random_bytes::<3>();
    let from = format!("203.{a}.{b}.{c}");
    let document = person.document(1, vec![]);
    let (mut client, ready) = Client::login_from(server, &person, document, Some(&from)).await;
    ready.unwrap();
    join_again(&mut client, &person, code).await?;
    Ok((person, client))
}

/// Joins, however often somebody else's entry comes first.
async fn join_again(client: &mut Client, person: &Person, code: &[u8]) -> Result<(), pb::Error> {
    loop {
        match change(client, person, join(person, code)).await {
            Err(e) if code_is_stale(&e) => {}
            other => return other.map(|_| ()),
        }
    }
}

fn code_is_stale(e: &pb::Error) -> bool {
    code(e) == ErrorCode::StaleHead
}

fn ban(person: &Person) -> Change {
    Change::Ban(pb::Ban {
        member: person.id().to_vec(),
        suspend: true,
        ..Default::default()
    })
}

fn unban(person: &Person) -> Change {
    Change::Unban(pb::Unban {
        member: person.id().to_vec(),
    })
}

/// A community with a channel, and `others` who joined it.
struct Scene {
    server: TestServer,
    owner: Person,
    client: Client,
    channel: u64,
    others: Vec<(Person, Client)>,
}

async fn scene(others: usize) -> Scene {
    let (server, owner, mut client) = founded_with(|c| c.behind_proxy = true).await;
    let channel = text_channel(&mut client, &owner).await;
    start_group(&mut client, &owner, channel).await;
    change(&mut client, &owner, invite(b"welcome"))
        .await
        .unwrap();
    let mut came = vec![];
    for _ in 0..others {
        came.push(joined(&server, b"welcome").await.unwrap());
    }
    Scene {
        server,
        owner,
        client,
        channel,
        others: came,
    }
}

/// Whether the server takes `token` for a text: what it says of one it takes
/// is at most that the group has to follow the log first.
async fn pays(server: &TestServer, channel: u64, answer: &pb::SendTokens, token: &Token) -> bool {
    let paid = payment(answer, std::slice::from_ref(token));
    let send_id = token.input[..16].to_vec();
    match sealed(server, sealed_text(channel, 1, vec![1; 64], send_id, paid)).await {
        Ok(_) => true,
        Err(e) if code(&e) == ErrorCode::GroupBehind => true,
        Err(e) if code(&e) == ErrorCode::StaleToken => false,
        Err(e) => panic!("{e:?}"),
    }
}

/// A stored file of the community, by its blob: as a message of before
/// brought it, whose secret whoever read that has for good.
async fn stored(server: &TestServer, bytes: &[u8]) -> String {
    use sha2::Digest as _;
    let blob: [u8; 16] = moose_server::random_bytes();
    sqlx::query(
        "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time, control)
         VALUES (1000000, 0, 1, '', 1, '\\x01', $1, false)",
    )
    .bind(now() as i64)
    .execute(&server.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO blobs (id, space, channel, uploader, size, token_hash, token_expires, read_hash,
                            complete, message, attached_at, created_at)
         VALUES ($1, 0, 1, '', $2, '\\x', 0, $3, true, 1000000, $4, $4)",
    )
    .bind(blob.as_slice())
    .bind(bytes.len() as i64)
    .bind(sha2::Sha256::digest(b"secret").to_vec())
    .bind(now() as i64)
    .execute(&server.pool)
    .await
    .unwrap();
    let blob: String = blob.iter().map(|b| format!("{b:02x}")).collect();
    std::fs::write(server.app.config.media_dir.join(&blob), bytes).unwrap();
    blob
}

/// Asks for a stored file from byte `from` on, with `pass`: the status and
/// what came.
async fn read(server: &TestServer, blob: &str, pass: Option<&str>, from: u64) -> (u16, Vec<u8>) {
    let mut asked = reqwest::Client::new()
        .get(format!("http://{}/v1/media/{blob}", server.addr))
        .bearer_auth(URL_SAFE_NO_PAD.encode(b"secret"));
    if let Some(pass) = pass {
        asked = asked.header("moose-pass", pass);
    }
    if from > 0 {
        asked = asked.header("range", format!("bytes={from}-"));
    }
    let answer = asked.send().await.unwrap();
    let status = answer.status().as_u16();
    (status, answer.bytes().await.unwrap().to_vec())
}

/// The pass a member's app makes of a READ token it fetched.
async fn own_pass(client: &mut Client) -> Option<String> {
    let (answer, tokens) = fetch_tokens(client, &[(Class::Read, 0, 1)]).await;
    let pass = payment(&answer, tokens[0].get(..1)?);
    Some(URL_SAFE_NO_PAD.encode(pass.encode_to_vec()))
}

/// Every request of the protocol, empty, by its number there.
fn every_request() -> Vec<Request> {
    (1..2000_u32)
        .filter_map(|number| {
            // The field's number with the kind of what has a length, as two
            // bytes of seven bits each, then the length: none.
            let key = number << 3 | 2;
            let frame = [(key & 0x7f | 0x80) as u8, (key >> 7) as u8, 0];
            pb::ClientFrame::decode(frame.as_slice()).ok()?.request
        })
        .collect()
}

// -- Who may ask ------------------------------------------------------------

/// Whoever has an account on the server, and isn't in its community, gets
/// nothing that is its members'. Nor does whoever was banned from it.
#[tokio::test]
async fn nobody_from_outside_is_answered_what_members_are() {
    let mut scene = scene(1).await;
    let (mut outside, _) = Client::login(&scene.server, &Person::new()).await;
    let requests = every_request();
    assert!(requests.len() > 50, "{}", requests.len());
    let of_members = |request: &&Request| requests_table::of(request).who == Who::Members;
    for request in requests.iter().filter(of_members) {
        let refused = outside.request(request.clone()).await;
        let refused = refused.expect_err(&format!("answered {request:?}"));
        assert_eq!(code(&refused), ErrorCode::NotAMember, "{request:?}");
    }

    let (mallory, theirs) = &mut scene.others[0];
    change(&mut scene.client, &scene.owner, ban(mallory))
        .await
        .unwrap();
    let asked = Request::GetEntries(pb::GetEntries::default());
    let refused = theirs.request(asked).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::Banned);
}

// -- How much ---------------------------------------------------------------

/// Many connections that ask at once get no more than one that asks by and
/// by, and a server that started anew has forgotten none of it.
#[tokio::test]
async fn asking_at_once_or_again_after_a_restart_gets_no_more_to_send() {
    let scene = scene(1).await;
    let (mallory, _) = &scene.others[0];
    let all = async |server: &TestServer, channel: u64| {
        let connections = (0..8).map(|_| async {
            let (mut client, _) = Client::login(server, mallory).await;
            let mut got = 0;
            for count in [64, 64, 16, 4, 1, 1] {
                let (_, tokens) = fetch_tokens(&mut client, &[(Class::Send, channel, count)]).await;
                got += tokens[0].len();
            }
            got
        });
        let got = futures_util::future::join_all(connections).await;
        got.into_iter().sum::<usize>()
    };
    let got = all(&scene.server, scene.channel).await;
    // 200 in an hour for somebody new, four more free in each, and what comes
    // back while this runs. The hour can end meanwhile.
    assert!((196..=220).contains(&got), "{got}");
    let server = scene.server.restart().await;
    let more = all(&server, scene.channel).await;
    assert!(more <= 20, "{more} more after a restart");
}

/// Somebody who asks accounts of their own in gets ten of them in a day,
/// however many links they make, however many join at once, and also after a
/// restart.
#[tokio::test]
async fn one_member_brings_in_ten_people_a_day_by_whatever_links() {
    let mut scene = scene(1).await;
    let (mallory, theirs) = &mut scene.others[0];
    for code in [b"mine".as_slice(), b"another"] {
        change(theirs, mallory, invite(code)).await.unwrap();
    }
    let at_once = (0..14).map(|n| {
        let code = if n % 2 == 0 {
            b"mine".as_slice()
        } else {
            b"another"
        };
        joined(&scene.server, code)
    });
    let came = futures_util::future::join_all(at_once).await;
    assert_eq!(came.iter().filter(|c| c.is_ok()).count(), 10);
    for refused in came.iter().filter_map(|c| c.as_ref().err()) {
        assert_eq!(code(refused), ErrorCode::EntryRefused, "{refused:?}");
    }

    let server = scene.server.restart().await;
    let refused = joined(&server, b"mine").await.err().unwrap();
    assert_eq!(code(&refused), ErrorCode::EntryRefused);
    let (mut asks, _) = Client::login(&server, &Person::new()).await;
    let preview = Request::PreviewInvite(pb::PreviewInvite {
        code_hash: invite_code_hash(b"mine").to_vec(),
    });
    let refused = asks.request(preview).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::RateLimited);
    // Whoever runs the community has no such limit, and nobody is kept from
    // joining by their link.
    joined(&server, b"welcome").await.unwrap();
}

/// Nor does a member get more in by handing on what their accounts signed,
/// as if giving it back.
#[tokio::test]
async fn joins_that_a_member_hands_on_count_too() {
    let mut scene = scene(1).await;
    let root = entry_hash(&scene.client.entries().await.unwrap()[0]).to_vec();
    let (mallory, theirs) = &mut scene.others[0];
    change(theirs, mallory, invite(b"mine")).await.unwrap();
    for n in 0..11 {
        let person = Person::new();
        let entry = theirs.entry(&person.identity, join(&person, b"mine")).await;
        let named = pb::CommunityEntry::decode(entry.body.as_slice()).unwrap();
        let relay = vouch(mallory, &root, named.sequence, &entry);
        let handed = theirs
            .request(Request::SubmitEntry(pb::SubmitEntry {
                entry: Some(entry),
                relay: Some(relay),
                ..Default::default()
            }))
            .await;
        match handed {
            Ok(_) => assert!(n < 10, "{n} came"),
            Err(refused) => {
                assert_eq!(n, 10, "{refused:?}");
                assert_eq!(code(&refused), ErrorCode::RateLimited);
            }
        }
    }
}

/// Who owns the community asks in as many as they like.
#[tokio::test]
async fn who_manages_the_community_asks_in_any_number() {
    let scene = scene(12).await;
    assert_eq!(scene.others.len(), 12);
}

/// The links of somebody kicked bring nobody in, in the next request.
#[tokio::test]
async fn a_kicked_members_links_bring_nobody_in() {
    let mut scene = scene(1).await;
    let (mallory, theirs) = &mut scene.others[0];
    change(theirs, mallory, invite(b"mine")).await.unwrap();
    joined(&scene.server, b"mine").await.unwrap();
    let kick = Change::Kick(pb::Kick {
        member: mallory.id().to_vec(),
        ..Default::default()
    });
    change(&mut scene.client, &scene.owner, kick).await.unwrap();
    joined(&scene.server, b"mine").await.err().unwrap();
}

// -- After a ban or a suspension --------------------------------------------

/// What somebody had before they were banned with their account gets them
/// nothing in the next request: neither the tokens and passes they kept, nor
/// the connection that stands, nor signing in anew. Unbanned, they can.
#[tokio::test]
async fn nothing_kept_from_before_a_ban_is_worth_anything_after_it() {
    let mut scene = scene(1).await;
    let (server, channel) = (&scene.server, scene.channel);
    let blob = stored(server, b"a picture").await;
    let (mallory, theirs) = &mut scene.others[0];
    make_home_account(server, mallory, "mallory").await;
    let (answer, tokens) = fetch_tokens(theirs, &[(Class::Send, channel, 2)]).await;
    let pass = own_pass(theirs).await.unwrap();
    assert!(pays(server, channel, &answer, &tokens[0][0]).await);
    assert_eq!(
        read(server, &blob, Some(&pass), 0).await,
        (200, b"a picture".to_vec())
    );

    change(&mut scene.client, &scene.owner, ban(mallory))
        .await
        .unwrap();
    assert!(!pays(server, channel, &answer, &tokens[0][1]).await);
    assert_eq!(read(server, &blob, Some(&pass), 0).await.0, 401);
    let suspended = async || {
        sqlx::query_scalar::<_, bool>(
            "SELECT suspended_at IS NOT NULL FROM home_accounts WHERE name = 'mallory'",
        )
        .fetch_one(&server.pool)
        .await
        .unwrap()
    };
    assert!(suspended().await);
    let (_, refused) = Client::login_with(server, mallory, mallory.document(1, vec![])).await;
    assert!(refused.is_err(), "signed in though suspended");

    change(&mut scene.client, &scene.owner, unban(mallory))
        .await
        .unwrap();
    assert!(!suspended().await);
    let (_, ready) = Client::login_with(server, mallory, mallory.document(1, vec![])).await;
    ready.unwrap();
}

/// What the server's operator suspended stays so after a ban and its end.
#[tokio::test]
async fn an_unban_doesnt_end_the_operators_suspension() {
    let mut scene = scene(1).await;
    let (mallory, _) = &scene.others[0];
    make_home_account(&scene.server, mallory, "mallory").await;
    moose_server::operator::suspend(&scene.server.pool, "mallory")
        .await
        .unwrap();
    for change_ in [ban(mallory), unban(mallory)] {
        change(&mut scene.client, &scene.owner, change_)
            .await
            .unwrap();
    }
    let still: bool = sqlx::query_scalar("SELECT suspended_at IS NOT NULL FROM home_accounts")
        .fetch_one(&scene.server.pool)
        .await
        .unwrap();
    assert!(still);
}

/// Nobody suspends an account by a ban they may not make.
#[tokio::test]
async fn a_ban_of_somebody_above_suspends_nobody() {
    let mut scene = scene(1).await;
    make_home_account(&scene.server, &scene.owner, "owner").await;
    let (mallory, theirs) = &mut scene.others[0];
    change(theirs, mallory, ban(&scene.owner))
        .await
        .unwrap_err();
    let suspended: i64 =
        sqlx::query_scalar("SELECT count(*) FROM home_accounts WHERE suspended_at IS NOT NULL")
            .fetch_one(&scene.server.pool)
            .await
            .unwrap();
    assert_eq!(suspended, 0);
}

/// Nor by the key that somebody above them had before, which stands in the
/// log for all to read: the log knows nobody by it any more.
#[tokio::test]
async fn a_ban_by_an_older_key_of_somebody_above_suspends_nobody() {
    let mut scene = scene(1).await;
    make_home_account(&scene.server, &scene.owner, "owner").await;
    let older = Person::new();
    let named = pb::RotationStatement {
        old_identity_key: older.id().to_vec(),
        new_identity_key: scene.owner.id().to_vec(),
        ..Default::default()
    };
    let statement = older
        .identity
        .sign(Purpose::RotationStatement, named.encode_to_vec());
    sqlx::query("INSERT INTO identity_rotations (old_identity_key, statement) VALUES ($1, $2)")
        .bind(older.id().as_bytes().as_slice())
        .bind(statement.encode_to_vec())
        .execute(&scene.server.pool)
        .await
        .unwrap();
    let may_ban = Change::CreateRole(pb::CreateRole {
        name: "moderators".into(),
        permissions: Permissions::BAN_MEMBERS.0,
        ..Default::default()
    });
    let role = change(&mut scene.client, &scene.owner, may_ban)
        .await
        .unwrap();
    let (mallory, theirs) = &mut scene.others[0];
    let give = Change::SetMemberRoles(pb::SetMemberRoles {
        member: mallory.id().to_vec(),
        roles: vec![role],
    });
    change(&mut scene.client, &scene.owner, give).await.unwrap();
    let refused = change(theirs, mallory, ban(&older)).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted, "{refused:?}");
    let suspended: i64 =
        sqlx::query_scalar("SELECT count(*) FROM home_accounts WHERE suspended_at IS NOT NULL")
            .fetch_one(&scene.server.pool)
            .await
            .unwrap();
    assert_eq!(suspended, 0);
    // A stranger's account they may.
    let stranger = Person::new();
    make_strangers_account(&scene.server, &stranger, "stranger").await;
    change(theirs, mallory, ban(&stranger)).await.unwrap();
}

/// What members' apps do over and over uses up none of the six times an hour
/// that a suspension may end tokens, also where it waits for its turn.
#[tokio::test]
async fn members_use_up_nothing_that_a_suspension_needs() {
    let scene = scene(1).await;
    let pool = &scene.server.pool;
    sqlx::query(
        "UPDATE tokens_ended SET raised_at = ARRAY[now(), now(), now()],
             raised_by_members_at = ARRAY[now(), now(), now()],
             owed_since = now(), owed_by_members = true",
    )
    .execute(pool)
    .await
    .unwrap();
    let number = async || -> i64 {
        sqlx::query_scalar("SELECT number FROM tokens_ended")
            .fetch_one(pool)
            .await
            .unwrap()
    };
    let before = number().await;
    moose_server::delivery::raise_owed(pool).await.unwrap();
    assert_eq!(number().await, before, "members have had their share");
    let (mallory, _) = &scene.others[0];
    make_home_account(&scene.server, mallory, "mallory").await;
    moose_server::operator::suspend(pool, "mallory")
        .await
        .unwrap();
    assert_eq!(number().await, before + 1);
}

/// Accounts banned one after another end everybody's tokens each time. Who
/// stays gets new ones each time, and has enough left to write with.
#[tokio::test]
async fn twenty_bans_in_a_minute_keep_nobody_else_from_writing() {
    let mut scene = scene(21).await;
    let (_, mut writes) = scene.others.pop().unwrap();
    for (n, (person, _)) in scene.others.iter().enumerate() {
        make_home_account(&scene.server, person, &format!("mallory{n}")).await;
    }
    for (person, _) in &scene.others {
        change(&mut scene.client, &scene.owner, ban(person))
            .await
            .unwrap();
        // As many as an app fetches at once for a channel.
        let (answer, tokens) = fetch_tokens(&mut writes, &[(Class::Send, scene.channel, 2)]).await;
        let token = tokens[0].first().expect("tokens after a ban");
        assert!(pays(&scene.server, scene.channel, &answer, token).await);
    }
}

// -- Files ------------------------------------------------------------------

/// A file's secret alone, which a message once gave, gets none of the
/// community's files; nor does a token of another kind.
#[tokio::test]
async fn a_files_secret_alone_gets_no_file() {
    let mut scene = scene(1).await;
    let blob = stored(&scene.server, b"a picture").await;
    let (_, theirs) = &mut scene.others[0];
    assert_eq!(read(&scene.server, &blob, None, 0).await.0, 401);
    assert_eq!(read(&scene.server, &blob, Some("AAAA"), 0).await.0, 401);
    let (answer, tokens) = fetch_tokens(theirs, &[(Class::Mention, 0, 1)]).await;
    let other = payment(&answer, &tokens[0]).encode_to_vec();
    let other = URL_SAFE_NO_PAD.encode(other);
    assert_eq!(read(&scene.server, &blob, Some(&other), 0).await.0, 401);
}

/// A pass gives as much as it is good for, whole files or parts of them, and
/// then nothing; a download cut short goes on with the next one.
#[tokio::test]
async fn a_pass_gives_no_more_than_it_is_good_for() {
    let mut scene = scene(1).await;
    let blob = stored(&scene.server, b"a long film").await;
    let (_, theirs) = &mut scene.others[0];
    let pass = own_pass(theirs).await.unwrap();
    assert_eq!(read(&scene.server, &blob, Some(&pass), 0).await.0, 200);
    assert_eq!(
        read(&scene.server, &blob, Some(&pass), 7).await,
        (206, b"film".to_vec())
    );
    let used: i64 = sqlx::query_scalar("SELECT used FROM read_passes")
        .fetch_one(&scene.server.pool)
        .await
        .unwrap();
    assert_eq!(used, 11 + 4);
    // All but one byte of what it is good for.
    sqlx::query("UPDATE read_passes SET used = (1::bigint << 30) - 1")
        .execute(&scene.server.pool)
        .await
        .unwrap();
    let at_once = (0..6).map(|_| read(&scene.server, &blob, Some(&pass), 0));
    let got = futures_util::future::join_all(at_once).await;
    assert_eq!(got.iter().filter(|(status, _)| *status == 200).count(), 1);
    assert_eq!(read(&scene.server, &blob, Some(&pass), 7).await.0, 401);
    let next = own_pass(theirs).await.unwrap();
    assert_eq!(
        read(&scene.server, &blob, Some(&next), 7).await,
        (206, b"film".to_vec())
    );
}

/// The passes of an hour run out, also over a restart.
#[tokio::test]
async fn nobody_gets_passes_without_end() {
    let scene = scene(1).await;
    let (mallory, _) = &scene.others[0];
    let all = async |server: &TestServer| {
        let (mut client, _) = Client::login(server, mallory).await;
        let mut got = 0;
        for count in [64, 64, 64, 16, 4, 1, 1] {
            let (_, tokens) = fetch_tokens(&mut client, &[(Class::Read, 0, count)]).await;
            got += tokens[0].len();
        }
        got
    };
    let got = all(&scene.server).await;
    assert!((196..=220).contains(&got), "{got}");
    let server = scene.server.restart().await;
    let more = all(&server).await;
    assert!(more <= 20, "{more} more after a restart");
}

// -- What a request can't get round -----------------------------------------

/// A device that the community's log doesn't list reads no channel, and so
/// gets into no call either, though its person may.
#[tokio::test]
async fn a_device_the_log_doesnt_list_gets_into_no_call() {
    let (server, owner, mut client) = founded_with(with_calls).await;
    let create = Change::CreateChannel(pb::CreateChannel {
        name: "voice".into(),
        kind: pb::ChannelKind::Voice as i32,
        ..Default::default()
    });
    let channel = change(&mut client, &owner, create).await.unwrap();
    let call = || {
        Request::JoinVoice(pb::JoinVoice {
            channel,
            ..Default::default()
        })
    };
    // The call server isn't there, which is asked only for who may.
    let may = client.request(call()).await;
    assert!(
        !matches!(&may, Err(e) if code(e) == ErrorCode::NotPermitted),
        "{may:?}"
    );
    let other = Person {
        device: SigningKey::generate(),
        recovery: RecoveryKey::parse(&owner.recovery.to_display()).unwrap(),
        identity: SigningKey::from_seed(&owner.identity.to_seed()),
    };
    let (mut unlisted, ready) =
        Client::login_with(&server, &other, other.document(2, vec![])).await;
    ready.unwrap();
    let refused = unlisted.request(call()).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted);
}

/// A community that went on at another server takes no file here any more,
/// whoever asks without a name too.
#[tokio::test]
async fn a_community_that_moved_takes_no_sealed_upload() {
    let mut scene = scene(1).await;
    let (_, theirs) = &mut scene.others[0];
    let (answer, tokens) = fetch_tokens(theirs, &[(Class::Upload, 0, 2)]).await;
    let upload = |token: &Token| {
        Request::CreateUpload(pb::CreateUpload {
            size: 100,
            read_hash: vec![7; 32],
            payment: Some(payment(&answer, std::slice::from_ref(token))),
            ..Default::default()
        })
    };
    sealed(&scene.server, upload(&tokens[0][0])).await.unwrap();
    let side = pb::Superseded {
        domain: "other.example".into(),
        space: 5,
        ..Default::default()
    };
    scene.server.app.community.supersede(side).await;
    let refused = sealed(&scene.server, upload(&tokens[0][1]))
        .await
        .unwrap_err();
    assert_eq!(code(&refused), ErrorCode::SpaceMoved, "{refused:?}");
}

// -- Slow mode --------------------------------------------------------------

/// A channel with slow mode of `seconds`, its group's epoch, and somebody on
/// two devices who may write there.
async fn slow_scene(seconds: u32) -> (TestServer, u64, u64, Signed, [Person; 2]) {
    let (server, owner, mut client) = founded().await;
    change(&mut client, &owner, invite(b"welcome"))
        .await
        .unwrap();
    let laptop = Person::new();
    let phone = Person {
        identity: SigningKey::from_seed(&laptop.identity.to_seed()),
        ..Person::new()
    };
    let listed = |device: &Person, name| {
        issue_device_certificate(&laptop.identity, device.device.public(), name, 1)
    };
    let content = DocumentContent {
        recovery: laptop.recovery.public(),
        address: moose_core::address::Address::parse("mallory@home.example").unwrap(),
        display_name: "Mallory".into(),
        devices: vec![listed(&laptop, "Laptop"), listed(&phone, "Phone")],
        revoked: vec![],
        version: 1,
    };
    let document = sign_document(&laptop.identity, &content);
    let mut app = signed_in(&server, &laptop, &document).await;
    let join = Change::Join(pb::Join {
        invite_code: b"welcome".to_vec(),
        identity_document: Some(document.clone()),
        ..Default::default()
    });
    change(&mut app, &laptop, join).await.unwrap();
    let create = Change::CreateChannel(pb::CreateChannel {
        name: "general".into(),
        slowmode_seconds: seconds,
        ..Default::default()
    });
    let channel = change(&mut client, &owner, create).await.unwrap();
    let epoch = start_group(&mut client, &owner, channel).await;
    (server, channel, epoch, document, [laptop, phone])
}

async fn signed_in(server: &TestServer, person: &Person, document: &Signed) -> Client {
    let (client, ready) = Client::login_with(server, person, document.clone()).await;
    ready.unwrap();
    client
}

/// The text `n`, which the secret of that number takes back.
fn slow_text(channel: u64, epoch: u64, n: u8) -> pb::SendMessage {
    pb::SendMessage {
        channel,
        epoch,
        envelope: vec![n; 64],
        send_id: vec![n; 16],
        delete_tag: moose_core::deletion::tag(&[n; 32]).to_vec(),
        ..Default::default()
    }
}

async fn taken(client: &mut Client, m: pb::SendMessage) -> Result<u64, pb::Error> {
    match client.request(Request::SendMessage(m)).await? {
        Reply::MessageAccepted(accepted) => Ok(accepted.id),
        other => panic!("unexpected reply {other:?}"),
    }
}

fn is_slowed(e: &pb::Error) {
    assert_eq!(code(e), ErrorCode::RateLimited, "{e:?}");
    assert!((1..=3600).contains(&e.slow_mode_seconds), "{e:?}");
}

/// Many at once, from two devices, a server that started anew and a message
/// deleted get nobody a second turn.
#[tokio::test]
async fn slow_mode_gives_one_turn_whatever_an_app_does() {
    let (server, channel, epoch, document, devices) = slow_scene(3600).await;
    let mut apps = vec![];
    for n in 0..8 {
        apps.push(signed_in(&server, &devices[n % 2], &document).await);
    }
    let at_once = apps.iter_mut().zip(1..).map(|(app, n)| async move {
        let sent = taken(app, slow_text(channel, epoch, n)).await;
        sent.map(|id| (id, n))
    });
    let (sent, refused): (Vec<_>, Vec<_>) = futures_util::future::join_all(at_once)
        .await
        .into_iter()
        .partition(Result::is_ok);
    assert_eq!((sent.len(), refused.len()), (1, 7));
    for e in &refused {
        is_slowed(e.as_ref().unwrap_err());
    }
    let (id, n) = *sent[0].as_ref().unwrap();

    let server = server.restart().await;
    for device in &devices {
        let mut app = signed_in(&server, device, &document).await;
        // The one that was stored is found, and no other goes.
        assert_eq!(taken(&mut app, slow_text(channel, epoch, n)).await, Ok(id));
        is_slowed(
            &taken(&mut app, slow_text(channel, epoch, 20))
                .await
                .unwrap_err(),
        );
    }
    let mut app = signed_in(&server, &devices[0], &document).await;
    let deletion = pb::SendMessage {
        channel,
        epoch,
        envelope: vec![0; 64],
        deletes: vec![pb::Deletion {
            id,
            secret: vec![n; 32],
        }],
        ..Default::default()
    };
    taken(&mut app, deletion.clone()).await.unwrap();
    is_slowed(
        &taken(&mut app, slow_text(channel, epoch, 21))
            .await
            .unwrap_err(),
    );
    is_slowed(&taken(&mut app, deletion).await.unwrap_err());
}

/// Every row of the database as text, each with its table.
async fn everything(pool: &PgPool) -> std::collections::BTreeSet<String> {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables
         WHERE table_schema = 'public' AND table_type = 'BASE TABLE'",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let mut all = std::collections::BTreeSet::new();
    for table in tables {
        let rows: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT t::text FROM \"{table}\" t"
        )))
        .fetch_all(pool)
        .await
        .unwrap();
        all.extend(rows.into_iter().map(|row| format!("{table} {row}")));
    }
    all
}

#[tokio::test]
async fn once_slow_mode_s_interval_is_over_nothing_stored_says_who_wrote() {
    let (server, channel, epoch, document, [laptop, _]) = slow_scene(3600).await;
    let mut app = signed_in(&server, &laptop, &document).await;
    let before = everything(&server.pool).await;
    let sent_at = now();
    taken(&mut app, slow_text(channel, epoch, 1)).await.unwrap();
    let forms = |bytes: &[u8]| -> [String; 2] {
        let hex = bytes.iter().map(|b| format!("{b:02x}")).collect();
        [hex, URL_SAFE_NO_PAD.encode(bytes)]
    };
    let hers = [laptop.id(), laptop.device.public()].map(|key| forms(key.as_bytes()));
    let names = |row: &String| hers.iter().flatten().any(|key| row.contains(key));
    let new = |now: &std::collections::BTreeSet<String>| -> Vec<String> {
        now.difference(&before).cloned().collect()
    };

    // While it holds her back, a mark says so, and doesn't name her.
    let during = new(&everything(&server.pool).await);
    let turns = |rows: &[String]| {
        let turns = rows.iter().filter(|row| row.starts_with("slow_turns "));
        turns.count()
    };
    assert_eq!(turns(&during), 1, "{during:#?}");
    assert!(!during.iter().any(names), "{during:#?}");

    let expire = moose_server::delivery::slow::expire;
    expire(&server.pool, sent_at + 3599).await.unwrap();
    assert_eq!(turns(&new(&everything(&server.pool).await)), 1);
    expire(&server.pool, now() + 3600).await.unwrap();
    let after = new(&everything(&server.pool).await);
    assert_eq!(turns(&after), 0);
    assert!(after.iter().any(|row| row.starts_with("messages ")));
    assert!(!after.iter().any(names), "{after:#?}");
    // What she used of a limit is counted under a mark of her own, which goes
    // once the limit is whole again and is with nothing else.
    let mark = &forms(&moose_server::counted_as(laptop.id().as_bytes()))[0];
    for row in after.iter().filter(|row| row.contains(mark)) {
        assert!(row.starts_with("allowances "), "{row}");
    }
}
