//! The gateway end to end, against a real PostgreSQL.
//!
//! Set MOOSE_TEST_DATABASE_URL to a server URL whose user may create
//! databases (`eval "$(scripts/test-db.sh)"` starts one). Each test makes
//! its own `moose_test_*` database and leaves it in place; drop those
//! databases when done.

mod common;

use common::*;
use moose_core::wait;

// -- Tests ----------------------------------------------------------------

#[tokio::test]
async fn founding_needs_the_claim_token_once_and_the_log_survives_a_restart() {
    let server = TestServer::start().await;
    let owner = Person::new();
    let (mut client, ready) = Client::login(&server, &owner).await;
    assert!(ready.needs_founding && !ready.member);

    let err = client
        .submit_with_token(found(&owner), "wrong")
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    let first = found(&owner);
    let token = server.claim_token.clone().unwrap();
    let accepted = client
        .submit_with_token(first.clone(), &token)
        .await
        .unwrap();
    assert_eq!(accepted.sequence, 0);
    // A repeat of the same entry is accepted again, not stored twice.
    assert_eq!(
        client
            .submit_with_token(first.clone(), &token)
            .await
            .unwrap()
            .sequence,
        0
    );

    let general = client
        .entry(
            owner.signer(),
            Change::CreateChannel(pb::CreateChannel {
                name: "general".into(),
                ..Default::default()
            }),
        )
        .await;
    client.submit(general).await.unwrap();
    let head = client.head().await;

    // No new setup link can be made once the server is set up.
    assert_eq!(server.app.community.new_claim_token().await.unwrap(), None);
    let server = server.restart().await;
    assert_eq!(server.claim_token, None);
    let (mut client, ready) = Client::login(&server, &owner).await;
    assert!(ready.member && !ready.needs_founding);
    assert_eq!(ready.head.unwrap(), head);
    let entries = client.entries().await.unwrap();
    assert_eq!(Community::replay(&entries).unwrap().channels.len(), 1);
}

#[tokio::test]
async fn a_new_member_joins_by_invite_and_members_see_it_happen() {
    let (server, owner, mut owner_client) = founded().await;
    let entry = owner_client.entry(owner.signer(), invite(b"welcome")).await;
    owner_client.submit(entry).await.unwrap();

    let alice = Person::new();
    let (mut alice_client, ready) = Client::login(&server, &alice).await;
    assert!(!ready.member);
    let outsider = Person::new();
    let (mut outsider_client, _) = Client::login(&server, &outsider).await;
    let preview = match alice_client
        .request(Request::PreviewInvite(pb::PreviewInvite {
            code_hash: invite_code_hash(b"welcome").to_vec(),
        }))
        .await
        .unwrap()
    {
        Reply::InvitePreview(p) => p,
        other => panic!("unexpected reply {other:?}"),
    };
    assert_eq!(
        (preview.name.as_str(), preview.member_count),
        ("Friends", 1)
    );
    let missing = alice_client
        .request(Request::PreviewInvite(pb::PreviewInvite {
            code_hash: invite_code_hash(b"nope").to_vec(),
        }))
        .await
        .unwrap_err();
    assert_eq!(code(&missing), ErrorCode::NotFound);
    // The log is for members only.
    assert_eq!(
        code(&alice_client.entries().await.unwrap_err()),
        ErrorCode::NotAMember
    );

    let entry = alice_client
        .entry(alice.signer(), join(&alice, b"welcome"))
        .await;
    alice_client.submit(entry.clone()).await.unwrap();
    let entries = alice_client.entries().await.unwrap();
    let replayed = Community::replay(&entries).unwrap();
    assert!(replayed.is_member(&alice.id()));
    assert_eq!(replayed.root_hash.to_vec(), preview.root_hash);

    // The owner's connection hears of the join.
    owner_client.head().await;
    let appended: Vec<_> = owner_client
        .events
        .iter()
        .filter_map(|e| match &e.event {
            Some(pb::event::Event::EntryAppended(s)) => Some(s.clone()),
            _ => None,
        })
        .collect();
    assert!(appended.contains(&entry));
    // Someone who is not a member hears nothing.
    outsider_client.head().await;
    assert!(outsider_client.events.is_empty());
}

#[tokio::test]
async fn a_login_must_answer_this_challenge_with_a_listed_device() {
    let server = TestServer::start().await;
    let alice = Person::new();

    // Signed over another server's name.
    let (mut client, challenge) = Client::open(&server).await;
    let signature = alice.device.sign(
        Purpose::LoginChallenge,
        pb::LoginChallenge {
            nonce: challenge.nonce,
            server_name: "other.example".into(),
        }
        .encode_to_vec(),
    );
    let auth = pb::Auth {
        identity_document: Some(alice.document(1, vec![])),
        device_key: alice.device.public().to_vec(),
        challenge_signature: Some(signature),
        ..Default::default()
    };
    assert_eq!(
        code(&client.request(Request::Auth(auth)).await.unwrap_err()),
        ErrorCode::BadSignature
    );

    // A device the document does not list.
    let stranger = Person {
        device: SigningKey::generate(),
        ..Person::new()
    };
    let foreign = alice.document(1, vec![]);
    let (_, result) = Client::login_with(&server, &stranger, foreign).await;
    assert_eq!(code(&result.unwrap_err()), ErrorCode::DeviceRevoked);

    // Once a newer document revokes the device, presenting the older one
    // does not bring it back.
    Client::login(&server, &alice).await;
    let revoking = sign_document(
        &alice.identity,
        &DocumentContent {
            recovery: alice.recovery.public(),
            address: Address::parse("someone@home.example").unwrap(),
            display_name: "Someone".into(),
            devices: vec![],
            revoked: vec![alice.device.public()],
            version: 2,
        },
    );
    let (_, result) = Client::login_with(&server, &alice, revoking).await;
    assert_eq!(code(&result.unwrap_err()), ErrorCode::DeviceRevoked);
    let (_, result) = Client::login_with(&server, &alice, alice.document(1, vec![])).await;
    assert_eq!(code(&result.unwrap_err()), ErrorCode::DeviceRevoked);
}

#[tokio::test]
async fn entries_must_be_the_signers_own_recent_and_on_the_head() {
    let (server, owner, mut owner_client) = founded().await;
    let alice = Person::new();
    let (mut alice_client, _) = Client::login(&server, &alice).await;

    // Alice relays an entry signed by the owner, with no vouch: refused as
    // not hers, whatever its time.
    let entry = owner_client.entry(owner.signer(), invite(b"x")).await;
    assert_eq!(
        code(&alice_client.submit(entry).await.unwrap_err()),
        ErrorCode::NotPermitted
    );
    let head = owner_client.head().await;
    let future = sign_entry(
        owner.signer(),
        head.sequence + 1,
        Some(head.hash.try_into().unwrap()),
        now() + 3600,
        invite(b"x"),
    );
    assert_eq!(
        code(&alice_client.submit(future).await.unwrap_err()),
        ErrorCode::NotPermitted
    );

    // An hour off the server's clock.
    let head = owner_client.head().await;
    let late = sign_entry(
        owner.signer(),
        head.sequence + 1,
        Some(head.hash.try_into().unwrap()),
        now() - 3600,
        invite(b"y"),
    );
    assert_eq!(
        code(&owner_client.submit(late).await.unwrap_err()),
        ErrorCode::Clock
    );

    // Two entries on one head: the second is stale.
    let a = owner_client.entry(owner.signer(), invite(b"a")).await;
    let b = owner_client.entry(owner.signer(), invite(b"b")).await;
    owner_client.submit(a).await.unwrap();
    assert_eq!(
        code(&owner_client.submit(b).await.unwrap_err()),
        ErrorCode::StaleHead
    );

    // A refused change names a reason a person can act on.
    let entry = alice_client
        .entry(alice.signer(), join(&alice, b"never made"))
        .await;
    let err = alice_client.submit(entry).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotFound);
    assert!(!err.reference.is_empty());
}

#[tokio::test]
async fn a_ban_shuts_out_the_member_and_their_network_until_a_new_invite() {
    let (server, owner, mut owner_client) = founded_with(|c| c.network_bans = true).await;
    let entry = owner_client.entry(owner.signer(), invite(b"old")).await;
    owner_client.submit(entry).await.unwrap();
    let alice = Person::new();
    let (mut alice_client, _) = Client::login(&server, &alice).await;
    let entry = alice_client
        .entry(alice.signer(), join(&alice, b"old"))
        .await;
    alice_client.submit(entry).await.unwrap();

    let ban = Change::Ban(pb::Ban {
        suspend: false,
        sealed_reason: Default::default(),
        member: alice.id().to_vec(),
        reason: "spam".into(),
    });
    let entry = owner_client.entry(owner.signer(), ban).await;
    owner_client.submit(entry).await.unwrap();
    // Her open connection is refused from its next request on, and so is
    // a new one; she still signs in, for the server's conversations.
    let refused = alice_client
        .request(Request::GetHead(pb::GetHead::default()))
        .await
        .unwrap_err();
    assert_eq!(code(&refused), ErrorCode::Banned);
    let (mut again, ready) = Client::login_with(&server, &alice, alice.document(1, vec![])).await;
    assert!(!ready.unwrap().member);
    let refused = again
        .request(Request::GetHead(pb::GetHead::default()))
        .await
        .unwrap_err();
    assert_eq!(code(&refused), ErrorCode::Banned);

    // Bob connects from the same network (all tests run on 127.0.0.1).
    let bob = Person::new();
    let (mut bob_client, _) = Client::login(&server, &bob).await;
    let entry = bob_client.entry(bob.signer(), join(&bob, b"old")).await;
    assert_eq!(
        code(&bob_client.submit(entry).await.unwrap_err()),
        ErrorCode::Banned
    );
    let entry = owner_client.entry(owner.signer(), invite(b"new")).await;
    owner_client.submit(entry).await.unwrap();
    let entry = bob_client.entry(bob.signer(), join(&bob, b"new")).await;
    bob_client.submit(entry).await.unwrap();
}

#[tokio::test]
async fn a_banned_persons_invite_lets_nobody_in_even_dated_back_and_vouched_for() {
    let (server, owner, mut owner_client) = founded().await;
    let root = entry_hash(&owner_client.entries().await.unwrap()[0]).to_vec();
    let mallory = Person::new();
    let entry = owner_client.entry(owner.signer(), invite(b"first")).await;
    owner_client.submit(entry).await.unwrap();
    let (mut mallory_client, _) = Client::login(&server, &mallory).await;
    let entry = mallory_client
        .entry(mallory.signer(), join(&mallory, b"first"))
        .await;
    mallory_client.submit(entry).await.unwrap();
    let entry = mallory_client
        .entry(mallory.signer(), invite(b"left behind"))
        .await;
    mallory_client.submit(entry).await.unwrap();
    let ban = Change::Ban(pb::Ban {
        member: mallory.id().to_vec(),
        ..Default::default()
    });
    let entry = owner_client.entry(owner.signer(), ban).await;
    owner_client.submit(entry).await.unwrap();

    // They come back under a new identity, by the invite they made.
    let again = Person::new();
    let (mut again_client, _) = Client::login(&server, &again).await;
    let entry = again_client
        .entry(again.signer(), join(&again, b"left behind"))
        .await;
    assert_eq!(
        code(&again_client.submit(entry.clone()).await.unwrap_err()),
        ErrorCode::EntryRefused
    );
    // A vouch by a member who may not ban doesn't let them in either.
    let helper = Person::new();
    let made = owner_client.entry(owner.signer(), invite(b"helper")).await;
    owner_client.submit(made).await.unwrap();
    let (mut helper_client, _) = Client::login(&server, &helper).await;
    let joining = helper_client
        .entry(helper.signer(), join(&helper, b"helper"))
        .await;
    helper_client.submit(joining).await.unwrap();
    let dated_back = again_client
        .entry(again.signer(), join(&again, b"left behind"))
        .await;
    let sequence = owner_client.head().await.sequence + 1;
    let relay = vouch(&helper, &root, sequence, &entry_hash(&dated_back));
    assert_eq!(
        code(&helper_client.relay(dated_back, relay).await.unwrap_err()),
        ErrorCode::EntryRefused
    );
}

/// Apps of 0.8.0 take any other refusal of a change given back for a server
/// hiding changes, and stop sending.
#[tokio::test]
async fn a_change_given_back_that_this_servers_settings_refuse_is_put_off_until_the_log_goes_on() {
    let (_server, owner, mut client) = founded().await;
    let founding = client.entries().await.unwrap().remove(0);
    let root = entry_hash(&founding).to_vec();
    let bot = Person::new();
    let card = moose_core::community::sign_card(
        &bot.device,
        bot.document_at("weather@bot.invalid", 1),
        "Weather",
        [7; 32],
        &[],
    );
    let add = Change::AddBot(pb::AddBot {
        card: Some(card),
        ..Default::default()
    });
    let entry = client.entry(owner.signer(), add).await;
    let sequence = client.head().await.sequence + 1;
    let relay = vouch(&owner, &root, sequence, &entry_hash(&entry));
    for _ in 0..2 {
        let err = client.relay(entry.clone(), relay.clone()).await;
        assert_eq!(code(&err.unwrap_err()), ErrorCode::RateLimited);
    }
    let err = client.submit(entry.clone()).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);

    let next = client.entry(owner.signer(), invite(b"next")).await;
    client.submit(next).await.unwrap();
    let err = client.relay(entry, relay).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::StaleHead);
}

/// A document of `person`'s that lists their device and `phone`.
fn with_phone(person: &Person, phone: &Person, version: u64, revoked: Vec<PublicKey>) -> Signed {
    let certificate =
        |d: &PublicKey| issue_device_certificate(&person.identity, *d, "Device", version);
    sign_document(
        &person.identity,
        &DocumentContent {
            recovery: person.recovery.public(),
            address: Address::parse("someone@home.example").unwrap(),
            display_name: "Someone".into(),
            devices: [person.device.public(), phone.device.public()]
                .iter()
                .map(certificate)
                .collect(),
            revoked,
            version,
        },
    )
}

/// The same person by another device of theirs.
fn by_phone(person: &Person) -> Person {
    Person {
        identity: SigningKey::from_seed(&person.identity.to_seed()),
        device: SigningKey::generate(),
        recovery: RecoveryKey::parse(&person.recovery.to_display()).unwrap(),
    }
}

#[tokio::test]
async fn a_device_signs_nothing_more_once_its_account_took_it_off() {
    let (server, owner, mut client) = founded().await;
    let root = entry_hash(&client.entries().await.unwrap()[0]).to_vec();
    let phone = by_phone(&owner);
    let lists = |version, revoked| {
        Change::UpdateIdentity(pb::UpdateIdentity {
            document: Some(with_phone(&owner, &phone, version, revoked)),
        })
    };
    // Before the log lists it, and as another device than the one signed in.
    let early = client.entry(phone.signer(), invite(b"early")).await;
    let log = &server.app.community;
    let submitted = async |entry: &Signed, device: &Person, relay: Option<pb::Relay>| {
        let (id, device) = (device.id(), device.device.public());
        let taken = log
            .submit(&id, &device, entry, "", relay.as_ref(), None, None, now())
            .await;
        taken.map(|a| a.sequence).map_err(|e| match e {
            moose_server::community::Failure::Refused(e) => e.code,
            moose_server::community::Failure::Server(e) => panic!("{e}"),
        })
    };
    let refused = Err(ErrorCode::NotPermitted);
    assert_eq!(submitted(&early, &phone, None).await, refused);
    let entry = client.entry(owner.signer(), lists(2, vec![])).await;
    client.submit(entry).await.unwrap();
    let entry = client.entry(phone.signer(), invite(b"phone")).await;
    assert_eq!(submitted(&entry, &owner, None).await, refused);
    submitted(&entry, &phone, None).await.unwrap();

    // Signed while it was listed, to come after what takes it off.
    let off = client
        .entry(owner.signer(), lists(3, vec![phone.device.public()]))
        .await;
    let next = client.head().await.sequence + 1;
    let late = sign_entry(
        phone.signer(),
        next + 1,
        Some(entry_hash(&off)),
        now(),
        invite(b"late"),
    );
    client.submit(off).await.unwrap();
    assert_eq!(submitted(&late, &phone, None).await, refused);
    // Nor by way of a member, whose vouch is good, or with its own.
    for by in [&owner, &phone] {
        let relay = vouch(by, &root, next + 1, &entry_hash(&late));
        assert_eq!(submitted(&late, by, Some(relay)).await, refused);
    }
    // Its vouch lets in no change of another's.
    let (stranger, device) = (Person::new(), &owner);
    let other = sign_entry(
        device.signer(),
        next + 1,
        Some(client.head().await.hash.try_into().unwrap()),
        now() - 3600,
        invite(b"other"),
    );
    let relay = vouch(&phone, &root, next + 1, &entry_hash(&other));
    let by_stranger = submitted(&other, &stranger, Some(relay)).await;
    assert_eq!(
        by_stranger,
        Err(ErrorCode::EntryRefused),
        "nobody vouches for its age"
    );
    let relay = vouch(&owner, &root, next + 1, &entry_hash(&other));
    submitted(&other, &stranger, Some(relay)).await.unwrap();

    // The apps judge the same.
    let mut replayed = Community::replay(&client.entries().await.unwrap()).unwrap();
    let head = client.head().await;
    let entry = client.entry(phone.signer(), invite(b"again")).await;
    assert_eq!(
        replayed.apply(&entry).unwrap_err(),
        moose_core::community::EntryError::UnlistedDevice
    );
    assert_eq!(submitted(&entry, &phone, None).await, refused);
    assert_eq!(client.head().await, head);
}

#[tokio::test]
async fn an_attestation_counts_only_from_the_device_that_is_signed_in_and_listed() {
    let (server, owner, mut client) = founded().await;
    let phone = by_phone(&owner);
    let state = Community::replay(&client.entries().await.unwrap()).unwrap();
    // The phone is signed in, but the log doesn't know it.
    let document = with_phone(&owner, &phone, 2, vec![]);
    let (mut by_it, ready) = Client::login_with(&server, &phone, document.clone()).await;
    ready.unwrap();
    let attest = |by: &Person, state: &Community| {
        Request::Attest(pb::Attest {
            attestation: Some(sign_attestation(by.signer(), state, now())),
        })
    };
    let err = by_it.request(attest(&phone, &state)).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    let lists = Change::UpdateIdentity(pb::UpdateIdentity {
        document: Some(document),
    });
    let entry = client.entry(owner.signer(), lists).await;
    client.submit(entry).await.unwrap();
    let state = Community::replay(&client.entries().await.unwrap()).unwrap();
    let err = by_it.request(attest(&owner, &state)).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    by_it.request(attest(&phone, &state)).await.unwrap();
}

#[tokio::test]
async fn a_member_attests_only_a_head_this_server_holds() {
    let (server, owner, mut owner_client) = founded().await;
    let entries = owner_client.entries().await.unwrap();
    let mut state = Community::replay(&entries).unwrap();
    let attest = |signed| {
        Request::Attest(pb::Attest {
            attestation: Some(signed),
        })
    };
    owner_client
        .request(attest(sign_attestation(owner.signer(), &state, now())))
        .await
        .unwrap();

    state.head_hash = [9; 32];
    let err = owner_client
        .request(attest(sign_attestation(owner.signer(), &state, now())))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::StaleHead);

    // Nor one dated ahead; where one is kept from before this rule, the next
    // takes its place.
    let mut state = Community::replay(&entries).unwrap();
    let ahead = sign_attestation(owner.signer(), &state, now() + 3600);
    let err = owner_client.request(attest(ahead)).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::Clock);
    sqlx::query("UPDATE attestations SET created_at = created_at + 3600")
        .execute(&server.pool)
        .await
        .unwrap();
    // Dated a second on: what is kept was signed over the same head.
    let next = sign_attestation(owner.signer(), &state, now() + 1);
    owner_client.request(attest(next.clone())).await.unwrap();
    let kept: Vec<u8> = sqlx::query_scalar("SELECT attestation FROM attestations")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(kept, next.encode_to_vec());
    state.head_hash = [9; 32];

    let stranger = Person::new();
    let (mut client, _) = Client::login(&server, &stranger).await;
    let err = client
        .request(attest(sign_attestation(stranger.signer(), &state, now())))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotAMember);

    // A member who moderates nothing attests too, but only moderators'
    // attestations are given out, so no number of members crowds them out.
    let entry = owner_client.entry(owner.signer(), invite(b"bob")).await;
    owner_client.submit(entry).await.unwrap();
    let bob = Person::new();
    let (mut bob_client, _) = Client::login(&server, &bob).await;
    let entry = bob_client.entry(bob.signer(), join(&bob, b"bob")).await;
    bob_client.submit(entry).await.unwrap();
    let joined = Community::replay(&bob_client.entries().await.unwrap()).unwrap();
    bob_client
        .request(attest(sign_attestation(bob.signer(), &joined, now() + 60)))
        .await
        .unwrap();

    // Members read the kept attestations; others don't.
    let Reply::Attestations(kept) = owner_client
        .request(Request::GetAttestations(pb::GetAttestations {}))
        .await
        .unwrap()
    else {
        panic!("no attestations")
    };
    assert_eq!(kept.attestations.len(), 1);
    assert_eq!(kept.attestations[0].signer, owner.id().to_vec());
    let err = client
        .request(Request::GetAttestations(pb::GetAttestations {}))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotAMember);
}

/// Signs a new device in from `address(n)` for n = 0, 1, ... (closing
/// each socket once signed in) until a sign-in is refused for the rate of
/// sign-ins, at most `most` times. Returns how many signed in first, the
/// refused client and its refusal. A refusal for sockets still open (one
/// just closed, not yet given back) is tried again.
async fn sign_in_until_slowed(
    server: &TestServer,
    address: impl Fn(usize) -> Option<String>,
    most: usize,
) -> (usize, Client, pb::Error) {
    for n in 0..most {
        let device = Person::new();
        let mut tries = 0;
        loop {
            let (client, ready) = Client::login_from(
                server,
                &device,
                device.document(1, vec![]),
                address(n).as_deref(),
            )
            .await;
            match ready {
                Ok(_) => break,
                Err(e) if e.message.starts_with("Slow down.") => return (n, client, e),
                Err(e) if e.message.contains("connections") && tries < 50 => {
                    tries += 1;
                    drop(client);
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
                Err(e) => panic!("sign-in {n} refused: {e:?}"),
            }
        }
    }
    panic!("no sign-in of {most} was refused for its rate");
}

#[tokio::test]
async fn sign_ins_from_one_address_are_rate_limited() {
    let server = TestServer::start().await;
    let most = 2 * moose_server::gateway::SIGN_INS_PER_NETWORK as usize;
    let (_, _, e) = sign_in_until_slowed(&server, |_| None, most).await;
    assert_eq!(code(&e), ErrorCode::RateLimited);
    assert!(e.message.starts_with("Slow down. Try again in"));
}

#[tokio::test]
async fn entries_are_refused_past_five_minutes_from_the_servers_clock() {
    let (_server, owner, mut owner_client) = founded().await;
    let head = owner_client.head().await;
    let at = |offset: u64, code_: &[u8]| {
        sign_entry(
            owner.signer(),
            head.sequence + 1,
            Some(head.hash.clone().try_into().unwrap()),
            now() + offset,
            invite(code_),
        )
    };
    // Six minutes ahead: refused, and nothing is stored.
    let err = owner_client.submit(at(360, b"six")).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::Clock);
    assert_eq!(owner_client.head().await, head);
    // Four minutes ahead: within the bound.
    owner_client.submit(at(240, b"four")).await.unwrap();
}

fn identity_updates(client: &Client) -> usize {
    client
        .events
        .iter()
        .filter(|e| matches!(e.event, Some(pb::event::Event::IdentityUpdated(_))))
        .count()
}

#[tokio::test]
async fn only_a_members_newer_document_reaches_other_members_once() {
    let (server, owner, mut owner_client) = founded().await;
    let entry = owner_client.entry(owner.signer(), invite(b"in")).await;
    owner_client.submit(entry).await.unwrap();
    let publish = |document| {
        Request::PublishIdentity(pb::PublishIdentity {
            identity_document: Some(document),
        })
    };

    let stranger = Person::new();
    let (mut stranger_client, _) = Client::login(&server, &stranger).await;
    let err = stranger_client
        .request(publish(stranger.document(2, vec![])))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotAMember);

    let alice = Person::new();
    let (mut alice_client, _) = Client::login(&server, &alice).await;
    let entry = alice_client
        .entry(alice.signer(), join(&alice, b"in"))
        .await;
    alice_client.submit(entry).await.unwrap();
    // Her own document again changes nothing and tells no one.
    alice_client
        .request(publish(alice.document(1, vec![])))
        .await
        .unwrap();
    // Someone else's document is refused.
    let err = alice_client
        .request(publish(owner.document(2, vec![])))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    alice_client
        .request(publish(alice.document(2, vec![])))
        .await
        .unwrap();
    alice_client
        .request(publish(alice.document(2, vec![])))
        .await
        .unwrap();

    owner_client.head().await;
    assert_eq!(identity_updates(&owner_client), 1);
}

#[tokio::test]
async fn requests_are_limited_per_connection() {
    let (_server, _owner, mut owner_client) = founded().await;
    let mut refused = None;
    for _ in 0..70 {
        if let Err(e) = owner_client
            .request(Request::GetHead(pb::GetHead::default()))
            .await
        {
            refused = Some(e);
            break;
        }
    }
    assert_eq!(
        code(&refused.expect("a refusal within 70 requests")),
        ErrorCode::RateLimited
    );
}

#[tokio::test]
async fn a_page_of_entries_holds_at_most_500() {
    let owner = Person::new();
    let mut entries = vec![found(&owner)];
    let mut state = Community::replay(&entries).unwrap();
    for n in 0..500u32 {
        let entry = sign_entry(
            owner.signer(),
            state.head_sequence + 1,
            Some(state.head_hash),
            now(),
            invite(&n.to_le_bytes()),
        );
        state.apply(&entry).unwrap();
        entries.push(entry);
    }
    let pool = fresh_database().await;
    for (sequence, entry) in entries.iter().enumerate() {
        sqlx::query("INSERT INTO governance_log (sequence, hash, entry) VALUES ($1, $2, $3)")
            .bind(sequence as i64)
            .bind(moose_core::community::entry_hash(entry).as_slice())
            .bind(entry.encode_to_vec())
            .execute(&pool)
            .await
            .unwrap();
    }
    let server = TestServer::start_on(pool).await;
    let (mut client, _) = Client::login(&server, &owner).await;
    let request = Request::GetEntries(pb::GetEntries {
        after: 0,
        from_start: true,
        limit: 1000,
    });
    let Ok(Reply::Entries(page)) = client.request(request).await else {
        panic!("expected entries")
    };
    assert_eq!(page.entries.len(), 500);
    assert_eq!(page.head.unwrap().sequence, 500);
}

#[tokio::test]
async fn pings_keep_a_connection_open_and_silence_closes_it() {
    let server =
        TestServer::start_with(fresh_database().await, std::time::Duration::from_secs(2)).await;
    let alice = Person::new();
    let (mut client, _) = Client::login(&server, &alice).await;
    for _ in 0..4 {
        tokio::time::sleep(std::time::Duration::from_millis(800)).await;
        client
            .socket
            .send(WsMessage::Ping(vec![1].into()))
            .await
            .unwrap();
    }
    // 3.2 s of pings, past the 2 s timeout: still open.
    client.head().await;
    // Then silence: the server closes the connection.
    let closed = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            match client.socket.next().await {
                Some(Ok(WsMessage::Close(_))) | None | Some(Err(_)) => return,
                Some(Ok(_)) => continue,
            }
        }
    })
    .await;
    assert!(closed.is_ok(), "the server closes a silent connection");
}

#[tokio::test]
async fn an_append_lost_to_a_database_outage_leaves_no_gap() {
    let (server, owner, mut owner_client) = founded().await;
    let database: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    // An insert into the log now takes until the database is cut off in the
    // middle of it.
    sqlx::query(
        "CREATE FUNCTION slow_insert() RETURNS trigger LANGUAGE plpgsql AS
         $$ BEGIN PERFORM pg_sleep(60); RETURN NEW; END $$",
    )
    .execute(&server.pool)
    .await
    .unwrap();
    sqlx::query("CREATE TRIGGER slow BEFORE INSERT ON governance_log FOR EACH ROW EXECUTE FUNCTION slow_insert()")
        .execute(&server.pool)
        .await
        .unwrap();
    let admin = PgPool::connect(&std::env::var("MOOSE_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let cut = {
        let admin = admin.clone();
        let database = database.clone();
        tokio::spawn(async move {
            let under_way = "SELECT EXISTS (SELECT 1 FROM pg_stat_activity
                WHERE datname = $1 AND wait_event = 'PgSleep')";
            while !sqlx::query_scalar::<_, bool>(under_way)
                .bind(&database)
                .fetch_one(&admin)
                .await
                .unwrap()
            {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "ALTER DATABASE {database} ALLOW_CONNECTIONS false"
            )))
            .execute(&admin)
            .await
            .unwrap();
            sqlx::query(
                "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = $1",
            )
            .bind(&database)
            .execute(&admin)
            .await
            .unwrap();
        })
    };
    let entry = owner_client.entry(owner.signer(), invite(b"lost")).await;
    let err = owner_client.submit(entry).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::Internal);
    cut.await.unwrap();
    // While the database is still unreachable, the head has not moved.
    assert_eq!(owner_client.head().await.sequence, 0);

    sqlx::query(sqlx::AssertSqlSafe(format!(
        "ALTER DATABASE {database} ALLOW_CONNECTIONS true"
    )))
    .execute(&admin)
    .await
    .unwrap();
    let pool = moose_server::db::connect(&format!(
        "{}/{database}",
        std::env::var("MOOSE_TEST_DATABASE_URL")
            .unwrap()
            .rsplit_once('/')
            .unwrap()
            .0
    ))
    .await
    .unwrap();
    sqlx::query("DROP TRIGGER slow ON governance_log")
        .execute(&pool)
        .await
        .unwrap();
    let entry = owner_client.entry(owner.signer(), invite(b"kept")).await;
    assert_eq!(owner_client.submit(entry).await.unwrap().sequence, 1);
    let sequences: Vec<i64> =
        sqlx::query_scalar("SELECT sequence FROM governance_log ORDER BY sequence")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(sequences, vec![0, 1]);
}

#[tokio::test]
async fn an_append_stored_without_its_acknowledgement_is_picked_up_from_the_table() {
    let (server, owner, mut owner_client) = founded().await;
    // The table moves ahead of the server's state, as when a commit lands
    // and its acknowledgement is lost.
    let landed = owner_client.entry(owner.signer(), invite(b"landed")).await;
    sqlx::query("INSERT INTO governance_log (sequence, hash, entry) VALUES (1, $1, $2)")
        .bind(moose_core::community::entry_hash(&landed).as_slice())
        .bind(landed.encode_to_vec())
        .execute(&server.pool)
        .await
        .unwrap();
    let clash = owner_client.entry(owner.signer(), invite(b"clash")).await;
    owner_client.submit(clash).await.unwrap_err();
    // The failed append re-reads the table: the head is the stored entry,
    // and the next append follows it.
    let head = owner_client.head().await;
    assert_eq!(head.sequence, 1);
    assert_eq!(
        head.hash,
        moose_core::community::entry_hash(&landed).to_vec()
    );
    let next = owner_client.entry(owner.signer(), invite(b"next")).await;
    assert_eq!(owner_client.submit(next).await.unwrap().sequence, 2);
}

/// A field added since 0.9.2 is skipped there whatever it holds, so an entry
/// a server took before its update can hold one that doesn't decode.
#[tokio::test]
async fn a_log_kept_from_before_the_update_is_read_as_it_was_then() {
    let (server, owner, mut owner_client) = founded().await;
    let entry = owner_client.entry(owner.signer(), invite(b"in")).await;
    owner_client.submit(entry).await.unwrap();
    let alice = Person::new();
    let (mut alice_client, _) = Client::login(&server, &alice).await;
    let entry = alice_client
        .entry(alice.signer(), join(&alice, b"in"))
        .await;
    alice_client.submit(entry).await.unwrap();
    // Alice removes this device from another of hers.
    let newest = alice.document(2, vec![alice.device.public()]);
    let update = Change::UpdateIdentity(pb::UpdateIdentity {
        document: Some(newest.clone()),
    });
    let mut body = alice_client.entry(alice.signer(), update).await.body;
    // Field 90, a message, as a number.
    body.extend([0xd0, 0x05, 7]);
    let stored = alice.identity.sign(Purpose::CommunityEntry, body);
    let pool = server.pool.clone();
    drop((owner_client, alice_client, server));
    sqlx::query("INSERT INTO governance_log (sequence, hash, entry) VALUES (3, $1, $2)")
        .bind(moose_core::community::entry_hash(&stored).as_slice())
        .bind(stored.encode_to_vec())
        .execute(&pool)
        .await
        .unwrap();

    let server = TestServer::start_on(pool).await;
    let (_, refused) = Client::login_with(&server, &alice, alice.document(1, vec![])).await;
    let refused = refused.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::DeviceRevoked);
    assert_eq!(refused.newest_document, Some(newest));
    let (mut owner_client, _) = Client::login(&server, &owner).await;
    assert_eq!(owner_client.entries().await.unwrap()[3], stored);
    let next = owner_client.entry(owner.signer(), invite(b"next")).await;
    assert_eq!(owner_client.submit(next).await.unwrap().sequence, 4);
}

#[tokio::test]
async fn an_entry_whose_commit_landed_unacknowledged_is_accepted_and_announced() {
    let (server, owner, mut owner_client) = founded().await;
    let entry = owner_client.entry(owner.signer(), invite(b"in")).await;
    owner_client.submit(entry).await.unwrap();
    let alice = Person::new();
    let (mut alice_client, _) = Client::login(&server, &alice).await;
    let entry = alice_client
        .entry(alice.signer(), join(&alice, b"in"))
        .await;
    alice_client.submit(entry).await.unwrap();

    let landed = owner_client.entry(owner.signer(), invite(b"landed")).await;
    sqlx::query("INSERT INTO governance_log (sequence, hash, entry) VALUES (3, $1, $2)")
        .bind(moose_core::community::entry_hash(&landed).as_slice())
        .bind(landed.encode_to_vec())
        .execute(&server.pool)
        .await
        .unwrap();
    // The insert fails on the stored row; the re-read finds this very entry.
    assert_eq!(
        owner_client.submit(landed.clone()).await.unwrap().sequence,
        3
    );
    alice_client.head().await;
    let announced = alice_client
        .events
        .iter()
        .any(|e| matches!(&e.event, Some(pb::event::Event::EntryAppended(s)) if *s == landed));
    assert!(announced, "members hear of the entry");
}

#[tokio::test]
async fn a_removed_members_attestation_is_not_kept() {
    let (server, owner, mut owner_client) = founded().await;
    let entry = owner_client.entry(owner.signer(), invite(b"in")).await;
    owner_client.submit(entry).await.unwrap();
    let alice = Person::new();
    let (mut alice_client, _) = Client::login(&server, &alice).await;
    let entry = alice_client
        .entry(alice.signer(), join(&alice, b"in"))
        .await;
    alice_client.submit(entry).await.unwrap();
    let state = Community::replay(&alice_client.entries().await.unwrap()).unwrap();
    // Storing an attestation now takes a second, so the ban arrives meanwhile.
    sqlx::query(
        "CREATE FUNCTION slow_attest() RETURNS trigger LANGUAGE plpgsql AS
         $$ BEGIN PERFORM pg_sleep(1); RETURN NEW; END $$",
    )
    .execute(&server.pool)
    .await
    .unwrap();
    sqlx::query("CREATE TRIGGER slow BEFORE INSERT ON attestations FOR EACH ROW EXECUTE FUNCTION slow_attest()")
        .execute(&server.pool)
        .await
        .unwrap();
    let ban = owner_client
        .entry(
            owner.signer(),
            Change::Ban(pb::Ban {
                suspend: false,
                sealed_reason: Default::default(),
                member: alice.id().to_vec(),
                reason: String::new(),
            }),
        )
        .await;
    let attest = Request::Attest(pb::Attest {
        attestation: Some(sign_attestation(alice.signer(), &state, now())),
    });
    let banning = async {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        owner_client.submit(ban).await
    };
    let (_, banned) = tokio::join!(alice_client.request(attest), banning);
    banned.unwrap();
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM attestations WHERE signer = $1")
        .bind(alice.id().as_bytes().as_slice())
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(kept, 0, "a removed member's attestation is kept");
}

#[tokio::test]
async fn sign_ins_are_limited_per_network_behind_a_proxy() {
    let server =
        TestServer::start_configured(fresh_database().await, |c| c.behind_proxy = true).await;
    // A different address in one /64 each time: one /64 shares one limit.
    let most = 2 * moose_server::gateway::SIGN_INS_PER_NETWORK as usize;
    sign_in_until_slowed(
        &server,
        |n| Some(format!("2001:db8:1:2::{:x}", n + 1)),
        most,
    )
    .await;
    let alice = Person::new();
    let (_, result) = Client::login_from(
        &server,
        &alice,
        alice.document(1, vec![]),
        Some("2001:db8:9::1"),
    )
    .await;
    result.unwrap();
}

#[tokio::test]
async fn presence_is_kept_only_for_members() {
    let (server, owner, _owner_client) = founded_with(|c| c.network_bans = true).await;
    let stranger = Person::new();
    Client::login(&server, &stranger).await;
    let rows: Vec<Vec<u8>> = sqlx::query_scalar("SELECT identity_key FROM member_presence")
        .fetch_all(&server.pool)
        .await
        .unwrap();
    assert!(!rows.contains(&stranger.id().to_vec()));
    // The owner signed in before founding, so is recorded at the next sign-in.
    Client::login(&server, &owner).await;
    let rows: Vec<Vec<u8>> = sqlx::query_scalar("SELECT identity_key FROM member_presence")
        .fetch_all(&server.pool)
        .await
        .unwrap();
    assert!(rows.contains(&owner.id().to_vec()));
}

#[tokio::test]
async fn without_network_bans_no_address_is_kept_and_a_ban_stays_with_the_member() {
    let (server, owner, mut owner_client) = founded_with(|c| c.network_bans = true).await;
    let entry = owner_client.entry(owner.signer(), invite(b"old")).await;
    owner_client.submit(entry).await.unwrap();
    // Addresses kept while bans extended to networks: Alice's, and the
    // ban's extension to her network.
    let alice = Person::new();
    let (mut alice_client, _) = Client::login(&server, &alice).await;
    let entry = alice_client
        .entry(alice.signer(), join(&alice, b"old"))
        .await;
    alice_client.submit(entry).await.unwrap();
    let ban = Change::Ban(pb::Ban {
        suspend: false,
        sealed_reason: Default::default(),
        member: alice.id().to_vec(),
        reason: String::new(),
    });
    let entry = owner_client.entry(owner.signer(), ban).await;
    owner_client.submit(entry).await.unwrap();
    let kept = |pool: sqlx::PgPool| async move {
        let rows: (i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM member_presence), (SELECT count(*) FROM ban_prefixes)",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        rows
    };
    let (presence, prefixes) = kept(server.pool.clone()).await;
    assert!(presence > 0 && prefixes > 0, "kept while on");

    // Turned off, the server forgets them as it starts, and keeps none.
    drop(alice_client);
    drop(owner_client);
    let server = server.restart_with(|c| c.network_bans = false).await;
    assert_eq!(kept(server.pool.clone()).await, (0, 0));
    let (_owner_client, _) = Client::login(&server, &owner).await;
    let bob = Person::new();
    let (mut bob_client, _) = Client::login(&server, &bob).await;
    // Bob shares Alice's network (every test runs on 127.0.0.1), and
    // joins with the invite made before her ban.
    let entry = bob_client.entry(bob.signer(), join(&bob, b"old")).await;
    bob_client.submit(entry).await.unwrap();
    assert_eq!(kept(server.pool.clone()).await, (0, 0));
    // The ban still holds for Alice herself.
    let (mut again, _) = Client::login(&server, &alice).await;
    let refused = again
        .request(Request::GetHead(pb::GetHead::default()))
        .await
        .unwrap_err();
    assert_eq!(code(&refused), ErrorCode::Banned);
}

#[tokio::test]
async fn an_app_that_cannot_read_a_handover_gets_the_log_up_to_it_and_is_told_to_update() {
    let (server, owner, mut owner_client) = founded().await;
    let entry = owner_client.entry(owner.signer(), invite(b"code")).await;
    owner_client.submit(entry).await.unwrap();
    let bob = Person::new();
    let (mut client, _) = Client::login(&server, &bob).await;
    let entry = client.entry(bob.signer(), join(&bob, b"code")).await;
    client.submit(entry).await.unwrap();
    let log = Community::replay(&client.entries().await.unwrap()).unwrap();
    let offer = Change::SetCommunity(log.offer(&owner.recovery, &bob.id()).unwrap());
    let entry = owner_client.entry(owner.signer(), offer).await;
    owner_client.submit(entry).await.unwrap();
    let before = client.entries().await.unwrap();
    let from = owner.id().to_vec();
    let take_over = Change::TakeOver(pb::TakeOver { from });
    let entry = client.entry(bob.signer(), take_over).await;
    client.submit(entry).await.unwrap();

    let request = |after: usize, from_start| {
        Request::GetEntries(pb::GetEntries {
            after: after as u64,
            from_start,
            limit: 500,
        })
    };
    let Ok(Reply::Entries(page)) = client.request(request(0, true)).await else {
        panic!("expected entries")
    };
    assert_eq!(page.entries, before);
    // An empty or repeated answer would leave it asking again at once.
    let refused = client
        .request(request(before.len() - 1, false))
        .await
        .unwrap_err();
    assert!(refused.message.contains("Update"), "{}", refused.message);
    assert_eq!(client.entries().await.unwrap().len(), before.len() + 1);
}

/// `attester`'s vouch for the entry at `sequence` with `hash`.
fn vouch(attester: &Person, root: &[u8], sequence: u64, hash: &[u8]) -> pb::Relay {
    let attestation = pb::Attestation {
        root_hash: root.to_vec(),
        head_sequence: sequence,
        head_hash: hash.to_vec(),
        created_at: now(),
        account: attester.id().to_vec(),
        device: attester.device.public().to_vec(),
    };
    pb::Relay {
        replaced: vec![],
        attester: attester.id().to_vec(),
        attestation: Some(
            attester
                .device
                .sign(Purpose::Vouch, attestation.encode_to_vec()),
        ),
    }
}

#[tokio::test]
async fn an_entry_signed_by_another_or_long_ago_is_added_only_with_a_members_vouch_for_it() {
    let (server, owner, mut owner_client) = founded().await;
    let root = entry_hash(&owner_client.entries().await.unwrap()[0]).to_vec();
    let alice = Person::new();
    let entry = owner_client.entry(owner.signer(), invite(b"alice")).await;
    owner_client.submit(entry).await.unwrap();
    let (mut alice_client, _) = Client::login(&server, &alice).await;
    let entry = alice_client
        .entry(alice.signer(), join(&alice, b"alice"))
        .await;
    alice_client.submit(entry).await.unwrap();

    // A join that this server never stored (as after a restore from an old
    // backup), relayed by alice.
    let entry = owner_client.entry(owner.signer(), invite(b"erin")).await;
    owner_client.submit(entry).await.unwrap();
    let erin = Person::new();
    let old = owner_client
        .entry(erin.signer(), join(&erin, b"erin"))
        .await;
    let sequence = owner_client.head().await.sequence + 1;
    let hash = entry_hash(&old);
    // A vouch must name this entry and this community, and be signed as a
    // vouch: an attestation of the same head does not do.
    let mut as_attestation = vouch(&alice, &root, sequence, &hash);
    let body = as_attestation.attestation.as_ref().unwrap().body.clone();
    as_attestation.attestation = Some(alice.device.sign(Purpose::Attestation, body));
    for relay in [
        vouch(&alice, &root, sequence + 1, &hash),
        vouch(&alice, &[0; 32], sequence, &hash),
        as_attestation,
    ] {
        assert_eq!(
            code(&alice_client.relay(old.clone(), relay).await.unwrap_err()),
            ErrorCode::NotPermitted
        );
    }
    // Another member's vouch adds it.
    alice_client
        .relay(old, vouch(&alice, &root, sequence, &hash))
        .await
        .unwrap();
    assert_eq!(owner_client.head().await.hash, hash.to_vec());

    // What a member wrote needs only their own: they or whoever it removed
    // may be the only one still holding it.
    let own = owner_client.entry(owner.signer(), invite(b"own")).await;
    let sequence = owner_client.head().await.sequence + 1;
    let relay = vouch(&owner, &root, sequence, &entry_hash(&own));
    alice_client.relay(own, relay).await.unwrap();

    // No vouch makes an entry from the future acceptable: it would stall
    // every later entry until its time.
    let head = owner_client.head().await;
    let future = sign_entry(
        owner.signer(),
        head.sequence + 1,
        Some(head.hash.clone().try_into().unwrap()),
        now() + 3600,
        invite(b"future"),
    );
    let relay = vouch(&alice, &root, head.sequence + 1, &entry_hash(&future));
    assert_eq!(
        code(&alice_client.relay(future, relay).await.unwrap_err()),
        ErrorCode::Clock
    );

    // A newcomer's join, relayed by another newcomer and vouched for by
    // the joiner: refused, the joiner was no member before it.
    let entry = owner_client.entry(owner.signer(), invite(b"carol")).await;
    owner_client.submit(entry).await.unwrap();
    let (carol, dave) = (Person::new(), Person::new());
    let (mut dave_client, _) = Client::login(&server, &dave).await;
    let joining = dave_client
        .entry(carol.signer(), join(&carol, b"carol"))
        .await;
    let sequence = dave_client.head().await.sequence + 1;
    let relay = vouch(&carol, &root, sequence, &entry_hash(&joining));
    assert_eq!(
        code(&dave_client.relay(joining.clone(), relay).await.unwrap_err()),
        ErrorCode::NotPermitted
    );

    // A member's vouch adds it. It is old, so the key packages carol's
    // device has here, published since, stay.
    sqlx::query("INSERT INTO key_packages (space, device_key, package) VALUES (0, $1, $2)")
        .bind(carol.device.public().to_vec())
        .bind(vec![1u8])
        .execute(&server.pool)
        .await
        .unwrap();
    let relay = vouch(&alice, &root, sequence, &entry_hash(&joining));
    alice_client.relay(joining, relay).await.unwrap();
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM key_packages WHERE device_key = $1")
        .bind(carol.device.public().to_vec())
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(kept, 1);
}

#[tokio::test]
async fn a_socket_reads_no_more_than_a_sign_in_before_it_signs_in() {
    let server = TestServer::start().await;
    let (mut client, _) = Client::open(&server).await;
    // A well-formed Auth frame four times the allowance, far under the
    // frame limit: never read whole, so never answered.
    let auth = pb::ClientFrame {
        request_id: 1,
        space: 0,
        request: Some(Request::Auth(pb::Auth {
            identity_document: None,
            device_key: vec![7; 4 * moose_server::gateway::SIGNING_IN_BYTES],
            challenge_signature: None,
            ..Default::default()
        })),
    };
    let _ = client
        .socket
        .send(WsMessage::Binary(auth.encode_to_vec().into()))
        .await;
    let next = tokio::time::timeout(std::time::Duration::from_secs(5), client.socket.next())
        .await
        .expect("the server closes the socket in time");
    assert!(
        !matches!(next, Some(Ok(WsMessage::Binary(_)))),
        "the server read an oversized frame before sign-in and answered it: {next:?}"
    );
}

/// Opens a gateway socket as a proxy would forward it for `address`,
/// returning the refusal's status if there is one.
async fn connect_from(
    server: &TestServer,
    address: &str,
) -> Result<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    u16,
> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let mut request = format!("ws://{}/v1/gateway", server.addr)
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("x-forwarded-for", address.parse().unwrap());
    match tokio_tungstenite::connect_async(request).await {
        Ok((socket, _)) => Ok(socket),
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) => {
            Err(response.status().as_u16())
        }
        Err(other) => panic!("connecting failed: {other}"),
    }
}

#[tokio::test]
async fn sockets_not_signed_in_from_a_few_sites_leave_room_for_everyone_else() {
    use moose_server::gateway::{SIGNING_IN, SIGNING_IN_PER_NETWORK, SIGNING_IN_PER_SITE};
    let server =
        TestServer::start_configured(fresh_database().await, |c| c.behind_proxy = true).await;
    // One /56 opens a full share from more of its /64s than its site's
    // share holds: that share is all it gets.
    let mut held = Vec::new();
    for network in 0..SIGNING_IN_PER_SITE / SIGNING_IN_PER_NETWORK + 1 {
        for _ in 0..SIGNING_IN_PER_NETWORK {
            match connect_from(&server, &format!("2001:db8:0:1{network:02x}::1")).await {
                Ok(socket) => held.push(socket),
                Err(status) => assert_eq!(status, 429),
            }
        }
    }
    assert_eq!(held.len(), SIGNING_IN_PER_SITE, "sockets one site holds");
    // Other sites hold every place left.
    for site in 0..(SIGNING_IN - SIGNING_IN_PER_SITE) / SIGNING_IN_PER_SITE {
        for n in 0..SIGNING_IN_PER_SITE {
            let network = n / SIGNING_IN_PER_NETWORK;
            let address = format!("2001:db8:{:x}:{network:x}::1", site + 1);
            held.push(connect_from(&server, &address).await.unwrap());
        }
    }
    assert_eq!(held.len(), SIGNING_IN);
    // A client elsewhere still signs in, and the socket that waited
    // longest is closed to make room for it (well before its sign-in
    // time runs out, which would close it with no code).
    let alice = Person::new();
    let (_, ready) = Client::login_from(
        &server,
        &alice,
        alice.document(1, vec![]),
        Some("198.51.100.7"),
    )
    .await;
    ready.unwrap();
    let oldest = &mut held[0];
    let closed = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            match oldest.next().await {
                Some(Ok(WsMessage::Binary(_) | WsMessage::Ping(_) | WsMessage::Pong(_))) => {}
                other => break other,
            }
        }
    })
    .await
    .expect("the oldest socket is closed in time");
    use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
    assert!(
        matches!(&closed, Some(Ok(WsMessage::Close(Some(f)))) if f.code == CloseCode::Again),
        "expected the oldest socket closed to try again, got {closed:?}"
    );
}

/// The next message on `socket` other than frames and pings, within 5 s:
/// how the server closed it.
async fn closing(
    socket: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
) -> Option<Result<WsMessage, tokio_tungstenite::tungstenite::Error>> {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            match socket.next().await {
                Some(Ok(WsMessage::Binary(_) | WsMessage::Ping(_) | WsMessage::Pong(_))) => {}
                other => break other,
            }
        }
    })
    .await
    .expect("the socket is closed within 5 s")
}

#[tokio::test]
async fn devices_behind_one_address_sign_in_together() {
    use moose_server::gateway::SOCKETS_PER_NETWORK;
    use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
    let server =
        TestServer::start_configured(fresh_database().await, |c| c.behind_proxy = true).await;
    // Every device a network may hold signed in reconnects at once, as
    // after a restart; past that, a sign-in waits, and its socket is
    // closed saying how long.
    let (signed_in, mut client, refused) = sign_in_until_slowed(
        &server,
        |_| Some("203.0.113.5".into()),
        2 * SOCKETS_PER_NETWORK,
    )
    .await;
    assert!(
        signed_in >= SOCKETS_PER_NETWORK,
        "{signed_in} of {SOCKETS_PER_NETWORK} devices signed in before {refused:?}"
    );
    match closing(&mut client.socket).await {
        Some(Ok(WsMessage::Close(Some(close)))) => {
            assert_eq!(close.code, CloseCode::Again);
            let wait: u64 = close.reason.split(' ').next().unwrap().parse().unwrap();
            assert!(
                refused.message.contains(&wait::after(wait)),
                "{:?} against {:?}",
                close.reason,
                refused.message
            );
        }
        other => panic!("expected a close to try again, got {other:?}"),
    }
}

#[tokio::test]
async fn a_device_removed_by_another_of_its_identity_s_sign_ins_is_disconnected() {
    use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
    let server = TestServer::start().await;
    let phone = Person::new();
    let v1 = phone.document(1, vec![]);
    let (mut phone_client, ready) = Client::login_with(&server, &phone, v1.clone()).await;
    ready.unwrap();
    // Another identity's document naming the phone's key as revoked
    // removes nothing of this one's.
    let stranger = Person::new();
    let (_s, ready) = Client::login_with(
        &server,
        &stranger,
        stranger.document(1, vec![phone.device.public()]),
    )
    .await;
    ready.unwrap();
    // Two requests: a removal taken as the phone's would close its socket
    // by the second.
    phone_client.head().await;
    phone_client.head().await;
    // The laptop of the same identity signs in with a document removing
    // the phone.
    let laptop = SigningKey::generate();
    let v2 = moose_core::identity::next_document(&phone.identity, &v1, |c| {
        let certificate = issue_device_certificate(&phone.identity, laptop.public(), "Laptop", 2);
        moose_core::identity::add_device(c, &certificate);
        moose_core::identity::revoke_device(c, &phone.device.public());
    })
    .unwrap();
    let as_laptop = Person {
        identity: SigningKey::generate(),
        device: laptop,
        recovery: RecoveryKey::generate(),
    };
    let (_l, ready) = Client::login_with(&server, &as_laptop, v2).await;
    ready.unwrap();
    match closing(&mut phone_client.socket).await {
        Some(Ok(WsMessage::Close(Some(close)))) => assert_eq!(close.code, CloseCode::Policy),
        other => panic!("expected the removed device's socket closed, got {other:?}"),
    }
}

/// A document whose version is far ahead is passed over for the one held,
/// and one held before that was checked still signs its person in.
#[tokio::test]
async fn a_document_whose_version_leaps_replaces_none() {
    use moose_server::identity::{LoginError, accept_document};
    let server = TestServer::start().await;
    let (pool, events) = (&server.pool, &server.app.events);
    let alice = Person::new();
    let leaping = alice.document((now() + 3_600) * 1_000, vec![]);
    let accept = || accept_document(pool, events, &leaping, None, None);
    let Err(LoginError::Api(refused)) = accept().await else {
        panic!("a first document that leaps is taken");
    };
    assert_eq!(refused.code, ErrorCode::EntryRefused);

    let first = alice.document(1, vec![]);
    accept_document(pool, events, &first, None, None)
        .await
        .unwrap();
    let (newest, stored) = accept().await.unwrap();
    assert_eq!((newest.version, stored), (1, None));

    // One a log took before versions were held to the time is stored here
    // like any other, and stays.
    let logged = moose_core::identity::KnownIdentity::first_seen(&leaping).unwrap();
    let (_, stored) = accept_document(pool, events, &leaping, Some(logged), None)
        .await
        .unwrap();
    assert_eq!(stored.as_ref(), Some(&leaping));
    let (newest, stored) = accept().await.unwrap();
    assert!(newest.version > 1 && stored.is_none());
}

/// Apps from before versions were held to the time pass such an entry on,
/// and take any other refusal of it for a server hiding changes.
#[tokio::test]
async fn an_entry_passed_on_whose_documents_version_leaps_is_put_off() {
    let (server, owner, mut client) = founded().await;
    let entry = client.entry(owner.signer(), invite(b"open")).await;
    client.submit(entry).await.unwrap();
    let guest = Person::new();
    let (mut joining, _) = Client::login(&server, &guest).await;
    let leaping = Change::Join(pb::Join {
        invite_code: b"open".to_vec(),
        identity_document: Some(guest.document((now() + 3_600) * 1_000, vec![])),
        ..Default::default()
    });
    let entry = joining.entry(guest.signer(), leaping).await;
    let refused = joining.submit(entry.clone()).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::EntryRefused, "{refused:?}");

    let root = entry_hash(&client.entries().await.unwrap()[0]).to_vec();
    let sequence = client.head().await.sequence + 1;
    let relay = vouch(&owner, &root, sequence, &entry_hash(&entry));
    let waits = client.relay(entry, relay).await.unwrap_err();
    assert_eq!(code(&waits), ErrorCode::RateLimited, "{waits:?}");
}

#[tokio::test]
async fn a_stored_document_closes_only_the_devices_it_newly_revokes() {
    use moose_server::identity::accept_document;
    let server = TestServer::start().await;
    let events = &server.app.events;
    let alice = Person::new();
    let (lost, sold) = (Person::new().device.public(), Person::new().device.public());
    let mut revocations = events.revocations();
    accept_document(&server.pool, events, &alice.document(1, vec![]), None, None)
        .await
        .unwrap();
    accept_document(
        &server.pool,
        events,
        &alice.document(2, vec![lost]),
        None,
        None,
    )
    .await
    .unwrap();
    let revoked = revocations.try_recv().expect("no removal published");
    assert_eq!(revoked.devices, vec![lost]);
    accept_document(
        &server.pool,
        events,
        &alice.document(3, vec![lost, sold]),
        None,
        None,
    )
    .await
    .unwrap();
    let revoked = revocations.try_recv().expect("no removal published");
    assert_eq!(revoked.devices, vec![sold]);
}

#[tokio::test]
async fn a_removal_stored_for_an_identity_with_no_stored_document_is_published() {
    use moose_core::identity::KnownIdentity;
    use moose_server::identity::accept_document;
    let server = TestServer::start().await;
    let events = &server.app.events;
    let alice = Person::new();
    let phone = alice.device.public();
    let mut revocations = events.revocations();
    // The community's log holds v2; the phone signs in presenting v1, so
    // the newest is the community's copy and nothing is stored.
    let v2 = alice.document(2, vec![]);
    let known = || Some(KnownIdentity::first_seen(&v2).unwrap());
    let (_, stored) = accept_document(
        &server.pool,
        events,
        &alice.document(1, vec![]),
        known(),
        None,
    )
    .await
    .unwrap();
    assert!(stored.is_none());
    // Another device stores v3, which removes the phone.
    let laptop = SigningKey::generate();
    let v3 = sign_document(
        &alice.identity,
        &DocumentContent {
            recovery: alice.recovery.public(),
            address: Address::parse("someone@home.example").unwrap(),
            display_name: "Someone".into(),
            devices: vec![issue_device_certificate(
                &alice.identity,
                laptop.public(),
                "Laptop",
                2,
            )],
            revoked: vec![phone],
            version: 3,
        },
    );
    accept_document(&server.pool, events, &v3, known(), None)
        .await
        .unwrap();
    let revoked = revocations.try_recv().expect("no removal published");
    assert_eq!(revoked.devices, vec![phone]);
}

#[tokio::test]
async fn sockets_not_signed_in_are_limited_per_network() {
    let server =
        TestServer::start_configured(fresh_database().await, |c| c.behind_proxy = true).await;
    let mut held = Vec::new();
    for _ in 0..moose_server::gateway::SIGNING_IN_PER_NETWORK {
        held.push(Client::open_from(&server, Some("192.0.2.1")).await);
    }
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let mut request = format!("ws://{}/v1/gateway", server.addr)
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("x-forwarded-for", "192.0.2.1".parse().unwrap());
    match tokio_tungstenite::connect_async(request).await {
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) => {
            assert_eq!(response.status(), 429)
        }
        other => panic!("expected 429, got {:?}", other.map(|_| ())),
    }
    // Another network is not held back.
    let alice = Person::new();
    let (_, ready) = Client::login_from(
        &server,
        &alice,
        alice.document(1, vec![]),
        Some("192.0.2.2"),
    )
    .await;
    ready.unwrap();
    // A closed socket gives its place back.
    drop(held.pop());
    let mut reopened = false;
    for _ in 0..50 {
        let mut request = format!("ws://{}/v1/gateway", server.addr)
            .into_client_request()
            .unwrap();
        request
            .headers_mut()
            .insert("x-forwarded-for", "192.0.2.1".parse().unwrap());
        if tokio_tungstenite::connect_async(request).await.is_ok() {
            reopened = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(reopened, "a closed socket gives its place back");
}

#[tokio::test]
async fn signed_in_non_members_are_limited_per_network_and_per_site() {
    use moose_server::gateway::{NON_MEMBER_SOCKETS_PER_NETWORK, NON_MEMBER_SOCKETS_PER_SITE};
    let server =
        TestServer::start_configured(fresh_database().await, |c| c.behind_proxy = true).await;
    // A new identity, free to make, signed in from `from`: never a member.
    let sign_in = |from: String| {
        let server = &server;
        async move {
            let person = Person::new();
            let (client, ready) =
                Client::login_from(server, &person, person.document(1, vec![]), Some(&from)).await;
            (client, ready.map(|_| ()).map_err(|e| code(&e)))
        }
    };
    let mut held = Vec::new();
    // Every /64 of one /56 (2001:db8:0:100::/56) holds its share, until
    // the site's are all held.
    let networks = NON_MEMBER_SOCKETS_PER_SITE / NON_MEMBER_SOCKETS_PER_NETWORK;
    for network in 0..networks {
        let from = format!("2001:db8:0:1{network:02x}::1");
        for _ in 0..NON_MEMBER_SOCKETS_PER_NETWORK {
            let (client, ready) = sign_in(from.clone()).await;
            assert_eq!(ready, Ok(()), "from {from}");
            held.push(client);
        }
        let (_, ready) = sign_in(from.clone()).await;
        assert_eq!(
            ready,
            Err(ErrorCode::RateLimited),
            "past a network's share, from {from}"
        );
    }
    let (_, ready) = sign_in("2001:db8:0:1ff::1".into()).await;
    assert_eq!(
        ready,
        Err(ErrorCode::RateLimited),
        "past a site's share, from a fresh /64"
    );
    // Another site is not held back.
    let (_, ready) = sign_in("2001:db8:0:200::1".into()).await;
    assert_eq!(ready, Ok(()));
    // A closed socket gives its places back.
    drop(held.pop());
    let mut reopened = false;
    for attempt in 0..50 {
        // Each from a fresh /64 of the site, so only the site's share counts.
        let (client, ready) = sign_in(format!("2001:db8:0:1{:02x}::1", 0x80 + attempt)).await;
        if ready.is_ok() {
            held.push(client);
            reopened = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(reopened, "a closed socket gives its places back");
}

#[tokio::test]
async fn a_class_behind_one_address_joins_and_stays_connected() {
    use moose_server::gateway::NON_MEMBER_SOCKETS_PER_NETWORK;
    let (server, owner, mut admin) = founded_with(|c| c.behind_proxy = true).await;
    let entry = admin.entry(owner.signer(), invite(b"welcome")).await;
    admin.submit(entry).await.unwrap();
    let sign_in = async |person: &Person| {
        let document = person.document(1, vec![]);
        let (client, ready) =
            Client::login_from(&server, person, document, Some("203.0.113.7")).await;
        ready.map(|_| client).map_err(|e| code(&e))
    };
    let mut class = Vec::new();
    for n in 0..40 {
        let person = Person::new();
        let mut client = sign_in(&person)
            .await
            .unwrap_or_else(|e| panic!("person {n}: {e:?}"));
        let entry = client
            .entry(person.signer(), join(&person, b"welcome"))
            .await;
        client.submit(entry).await.unwrap();
        class.push((person, client));
    }
    // Accounts here in no community hold nobody up, and aren't held up.
    let mut strangers = Vec::new();
    for n in 0..=NON_MEMBER_SOCKETS_PER_NETWORK {
        let person = Person::new();
        // Signed in once, elsewhere, as making an account does.
        let document = person.document(1, vec![]);
        let (_, ready) = Client::login_from(&server, &person, document, Some("198.51.100.1")).await;
        ready.expect("signed in elsewhere");
        make_home_account(&server, &person, &format!("person{n}")).await;
        strangers.push(sign_in(&person).await.expect("an account here"));
    }
    // Whoever is neither still has only the few places there are.
    for _ in 0..NON_MEMBER_SOCKETS_PER_NETWORK {
        strangers.push(sign_in(&Person::new()).await.expect("a place is free"));
    }
    assert_eq!(
        sign_in(&Person::new()).await.err(),
        Some(ErrorCode::RateLimited)
    );
    // Joining and leaving again gets nobody one more.
    let (person, mut client) = class.pop().unwrap();
    let entry = client
        .entry(person.signer(), Change::Leave(pb::Leave {}))
        .await;
    client.submit(entry).await.unwrap();
    assert_eq!(told_and_closed(client).await.1, 1013, "who left gives way");
    let (person, client) = class.pop().unwrap();
    let kick = Change::Kick(pb::Kick {
        member: person.id().to_vec(),
        ..Default::default()
    });
    let entry = admin.entry(owner.signer(), kick).await;
    let sequence = admin.submit(entry).await.unwrap().sequence;
    let (told, closed) = told_and_closed(client).await;
    assert_eq!(closed, 1013, "who was removed gives way");
    assert!(told.contains(&sequence), "and hears of it first: {told:?}");
}

#[tokio::test]
async fn only_joining_the_community_frees_a_place_and_open_sign_ups_hold_one() {
    use moose_server::gateway::NON_MEMBER_SOCKETS_PER_NETWORK;
    let (server, _owner, _admin) = founded_with(|c| c.behind_proxy = true).await;
    let sign_in = async |person: &Person, from: &str| {
        let document = person.document(1, vec![]);
        let (client, ready) = Client::login_from(&server, person, document, Some(from)).await;
        ready.map(|_| client).map_err(|e| code(&e))
    };
    // An account made by open sign-up, in no community.
    let person = Person::new();
    drop(sign_in(&person, "198.51.100.1").await.unwrap());
    make_home_account(&server, &person, "opened").await;
    sqlx::query("UPDATE home_accounts SET open_signup = true WHERE name = 'opened'")
        .execute(&server.pool)
        .await
        .unwrap();
    let mut client = sign_in(&person, "203.0.113.7").await.unwrap();
    // Starting a conversation makes it a member there, not of the community.
    let space = client.create_space(pb::SpaceKind::Group).await.unwrap();
    client.open_space(space).await.unwrap();
    client
        .submit(found_conversation(&person, pb::SpaceKind::Group))
        .await
        .unwrap();
    let mut others = Vec::new();
    for _ in 1..NON_MEMBER_SOCKETS_PER_NETWORK {
        let other = sign_in(&Person::new(), "203.0.113.7").await;
        others.push(other.expect("a place is free"));
    }
    assert_eq!(
        sign_in(&Person::new(), "203.0.113.7").await.err(),
        Some(ErrorCode::RateLimited),
        "neither an open sign-up nor a conversation frees a place"
    );
}

/// Asks `client`'s server something, then reads until the server closes the
/// connection: the log entries it told of, and the close code.
async fn told_and_closed(mut client: Client) -> (Vec<u64>, u16) {
    let request = pb::ClientFrame {
        request_id: 99,
        space: 0,
        request: Some(Request::GetHead(pb::GetHead::default())),
    };
    let _ = client
        .socket
        .send(WsMessage::Binary(request.encode_to_vec().into()))
        .await;
    let mut told = Vec::new();
    let read = async {
        while let Some(Ok(message)) = client.socket.next().await {
            match message {
                WsMessage::Close(close) => return close.map_or(0, |c| u16::from(c.code)),
                WsMessage::Binary(bytes) => {
                    if let Some(Frame::Event(pb::Event {
                        event: Some(pb::event::Event::EntryAppended(entry)),
                    })) = pb::ServerFrame::decode(bytes.as_ref()).unwrap().frame
                    {
                        let entry = pb::CommunityEntry::decode(entry.body.as_slice()).unwrap();
                        told.push(entry.sequence);
                    }
                }
                _ => {}
            }
        }
        0
    };
    let closed = tokio::time::timeout(std::time::Duration::from_secs(10), read).await;
    (told, closed.expect("the connection closes"))
}

/// `person`'s document, version `version`, listing `devices`.
fn listing(person: &Person, version: u64, devices: &[PublicKey]) -> Signed {
    let certificate = |d: &PublicKey| issue_device_certificate(&person.identity, *d, "Laptop", 1);
    sign_document(
        &person.identity,
        &DocumentContent {
            recovery: person.recovery.public(),
            address: Address::parse("someone@home.example").unwrap(),
            display_name: "Someone".into(),
            devices: devices.iter().map(certificate).collect(),
            revoked: vec![],
            version,
        },
    )
}

/// `person` joined and signed in, with key packages here.
async fn member_with_packages(server: &TestServer, person: &Person) -> Client {
    let (mut client, _) = Client::login(server, person).await;
    let entry = client
        .entry(person.signer(), join(person, b"welcome"))
        .await;
    client.submit(entry).await.unwrap();
    let publish = pb::PublishKeyPackages {
        packages: vec![],
        last_resort: device(person).last_resort_key_package().unwrap(),
    };
    let request = Request::PublishKeyPackages(publish);
    client.request(request).await.unwrap();
    client
}

fn lists(document: Signed) -> Change {
    Change::UpdateIdentity(pb::UpdateIdentity {
        document: Some(document),
    })
}

#[tokio::test]
async fn a_member_cannot_list_the_device_another_publishes_key_packages_with() {
    let (server, owner, mut owner_client) = founded().await;
    let root = entry_hash(&owner_client.entries().await.unwrap()[0]).to_vec();
    let entry = owner_client.entry(owner.signer(), invite(b"welcome")).await;
    owner_client.submit(entry).await.unwrap();
    let (alice, mallory) = (Person::new(), Person::new());
    let _alice_client = member_with_packages(&server, &alice).await;
    let mut client = member_with_packages(&server, &mallory).await;
    let own = mallory.device.public();

    let taking = lists(listing(&mallory, 2, &[own, alice.device.public()]));
    let entry = client.entry(mallory.signer(), taking).await;
    let refused = client.submit(entry.clone()).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted);

    // Offered once it is too old to be taken as its author's own, with a
    // vouch of theirs.
    let sequence = client.head().await.sequence + 1;
    let relay = vouch(&mallory, &root, sequence, &entry_hash(&entry));
    let late = server
        .app
        .community
        .submit(
            &mallory.id(),
            &own,
            &entry,
            "",
            Some(&relay),
            None,
            None,
            now() + 600,
        )
        .await;
    match late {
        Err(moose_server::community::Failure::Refused(e)) => {
            assert_eq!(e.code, ErrorCode::RateLimited)
        }
        other => panic!("{other:?}"),
    }
    // Nor does another member's vouch bring it in.
    let relay = vouch(&owner, &root, sequence, &entry_hash(&entry));
    for _ in 0..2 {
        let refused = owner_client.relay(entry.clone(), relay.clone()).await;
        assert_eq!(code(&refused.unwrap_err()), ErrorCode::RateLimited);
    }

    // A device of their own is listed as ever.
    let phone = SigningKey::generate().public();
    let entry = client
        .entry(mallory.signer(), lists(listing(&mallory, 2, &[own, phone])))
        .await;
    client.submit(entry).await.unwrap();
}

#[tokio::test]
async fn devices_a_member_listed_first_still_join_with_their_owner() {
    let (server, owner, mut owner_client) = founded().await;
    let entry = owner_client.entry(owner.signer(), invite(b"welcome")).await;
    owner_client.submit(entry).await.unwrap();
    let (alice, mallory) = (Person::new(), Person::new());
    let (laptop, phone) = (alice.device.public(), SigningKey::generate().public());
    let mut client = member_with_packages(&server, &mallory).await;
    let taking = lists(listing(
        &mallory,
        2,
        &[mallory.device.public(), laptop, phone],
    ));
    let entry = client.entry(mallory.signer(), taking).await;
    client.submit(entry).await.unwrap();

    let document = listing(&alice, 1, &[laptop, phone]);
    let (mut client, _) = Client::login_with(&server, &alice, document.clone()).await;
    let joining = Change::Join(pb::Join {
        invite_code: b"welcome".to_vec(),
        identity_document: Some(document),
        ..Default::default()
    });
    let entry = client.entry(alice.signer(), joining).await;
    client.submit(entry).await.unwrap();
}

/// `person`'s account here, with a session of their device, which showed that
/// it holds its key (`proved`).
async fn account_with_session(server: &TestServer, name: &str, person: &Person, proved: bool) {
    make_strangers_account(server, person, name).await;
    let device = person.device.public().to_vec();
    sqlx::query(
        "INSERT INTO account_sessions (token_hash, name, expires_at, device_key, proved_device)
         VALUES ($1, $2, now() + interval '1 day', $1, CASE WHEN $3 THEN $1 END)",
    )
    .bind(device)
    .bind(name)
    .bind(proved)
    .execute(&server.pool)
    .await
    .unwrap();
}

/// Someone with an account here who hasn't joined yet has no key packages in
/// the community, but their device signed in to the account.
#[tokio::test]
async fn a_member_cannot_list_a_device_that_is_signed_in_to_anothers_account_here() {
    let (server, owner, mut owner_client) = founded().await;
    let entry = owner_client.entry(owner.signer(), invite(b"welcome")).await;
    owner_client.submit(entry).await.unwrap();
    let (alice, erin, mallory) = (Person::new(), Person::new(), Person::new());
    account_with_session(&server, "alice", &alice, true).await;
    account_with_session(&server, "erin", &erin, false).await;
    let mut client = member_with_packages(&server, &mallory).await;
    let own = mallory.device.public();

    let taking = lists(listing(&mallory, 2, &[own, alice.device.public()]));
    let entry = client.entry(mallory.signer(), taking).await;
    let refused = client.submit(entry).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted);
    // A session that only names a device says nothing of whose it is.
    let naming = lists(listing(&mallory, 2, &[own, erin.device.public()]));
    let entry = client.entry(mallory.signer(), naming).await;
    client.submit(entry).await.unwrap();

    // Its owner's other device lists it, also under a key they had before.
    let earlier = Person::new();
    let statement =
        moose_core::identity::sign_rotation(&earlier.recovery, earlier.id(), alice.id(), now());
    sqlx::query("INSERT INTO identity_rotations (old_identity_key, statement) VALUES ($1, $2)")
        .bind(earlier.id().to_vec())
        .bind(statement.encode_to_vec())
        .execute(&server.pool)
        .await
        .unwrap();
    for person in [&alice, &earlier] {
        let phone = SigningKey::generate();
        let joining = Change::Join(pb::Join {
            invite_code: b"welcome".to_vec(),
            identity_document: Some(listing(person, 1, &[phone.public(), alice.device.public()])),
            ..Default::default()
        });
        let signer = Signer {
            account: person.id(),
            device: &phone,
        };
        let entry = client.entry(signer, joining).await;
        let community = &server.app.community;
        let (id, phone, at) = (person.id(), phone.public(), now());
        let taken = community.submit(&id, &phone, &entry, "", None, None, None, at);
        taken.await.unwrap();
    }

    // Given back by another it is refused as well, but for what a server put
    // back to a backup may have taken before: the log goes on by it.
    let root = entry_hash(&client.entries().await.unwrap()[0]).to_vec();
    for (version, restored) in [(3, false), (4, true)] {
        if restored {
            sqlx::query("INSERT INTO server_settings (name, value) VALUES ('restored', $1)")
                .bind(format!(r#"{{"went_back":true,"at":{}}}"#, now()).into_bytes())
                .execute(&server.pool)
                .await
                .unwrap();
        }
        let taking = listing(&mallory, version, &[own, alice.device.public()]);
        let entry = client.entry(mallory.signer(), lists(taking)).await;
        let attestation = pb::Attestation {
            root_hash: root.clone(),
            head_sequence: client.head().await.sequence + 1,
            head_hash: entry_hash(&entry).to_vec(),
            created_at: now(),
            account: owner.id().to_vec(),
            device: owner.device.public().to_vec(),
        };
        let attestation = attestation.encode_to_vec();
        let vouched = pb::Relay {
            replaced: vec![],
            attester: owner.id().to_vec(),
            attestation: Some(owner.device.sign(Purpose::Vouch, attestation)),
        };
        let taken = owner_client.relay(entry, vouched).await;
        let refused = taken.err().map(|e| code(&e));
        let expected = (!restored).then_some(ErrorCode::RateLimited);
        assert_eq!(refused, expected);
    }
}

#[tokio::test]
async fn a_device_lists_itself_though_its_packages_name_who_had_it_before() {
    let (server, owner, mut owner_client) = founded().await;
    let entry = owner_client.entry(owner.signer(), invite(b"welcome")).await;
    owner_client.submit(entry).await.unwrap();
    let (alice, bob) = (Person::new(), Person::new());
    let _alice_client = member_with_packages(&server, &alice).await;
    let mut bob_client = member_with_packages(&server, &bob).await;

    // Alice's laptop is Bob's now; her document here still lists it.
    let laptop = Person {
        identity: SigningKey::from_seed(&bob.identity.to_seed()),
        device: SigningKey::from_seed(&alice.device.to_seed()),
        recovery: RecoveryKey::generate(),
    };
    let document = listing(&bob, 2, &[bob.device.public(), laptop.device.public()]);
    let entry = bob_client
        .entry(bob.signer(), lists(document.clone()))
        .await;
    let refused = bob_client.submit(entry).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted);
    let (mut laptop_client, _) = Client::login_with(&server, &laptop, document.clone()).await;
    let entry = laptop_client.entry(laptop.signer(), lists(document)).await;
    laptop_client.submit(entry).await.unwrap();
}

/// Listed by another member before they first connected, with packages of
/// their own here since.
#[tokio::test]
async fn devices_a_member_listed_first_come_back_with_their_owner() {
    let (server, owner, mut owner_client) = founded().await;
    let entry = owner_client.entry(owner.signer(), invite(b"welcome")).await;
    owner_client.submit(entry).await.unwrap();
    let (alice, mallory) = (Person::new(), Person::new());
    let phone = Person {
        identity: SigningKey::from_seed(&alice.identity.to_seed()),
        device: SigningKey::generate(),
        recovery: RecoveryKey::generate(),
    };
    let devices = [alice.device.public(), phone.device.public()];
    let mut client = member_with_packages(&server, &mallory).await;
    let taking = lists(listing(
        &mallory,
        2,
        &[mallory.device.public(), devices[0], devices[1]],
    ));
    let entry = client.entry(mallory.signer(), taking).await;
    client.submit(entry).await.unwrap();

    let document = listing(&alice, 1, &devices);
    let joining = || {
        Change::Join(pb::Join {
            invite_code: b"welcome".to_vec(),
            identity_document: Some(document.clone()),
            ..Default::default()
        })
    };
    let (mut laptop, _) = Client::login_with(&server, &alice, document.clone()).await;
    let entry = laptop.entry(alice.signer(), joining()).await;
    laptop.submit(entry).await.unwrap();
    let (mut other, _) = Client::login_with(&server, &phone, document.clone()).await;
    let publish = pb::PublishKeyPackages {
        packages: vec![],
        last_resort: device(&phone).last_resort_key_package().unwrap(),
    };
    other
        .request(Request::PublishKeyPackages(publish))
        .await
        .unwrap();

    let entry = laptop
        .entry(alice.signer(), Change::Leave(pb::Leave {}))
        .await;
    laptop.submit(entry).await.unwrap();
    let entry = laptop.entry(alice.signer(), joining()).await;
    laptop.submit(entry).await.unwrap();
}

/// While someone is out of the community, their packages still name them.
#[tokio::test]
async fn the_devices_of_someone_who_left_cannot_be_listed_by_another() {
    let (server, owner, mut owner_client) = founded().await;
    let entry = owner_client.entry(owner.signer(), invite(b"welcome")).await;
    owner_client.submit(entry).await.unwrap();
    let (alice, mallory) = (Person::new(), Person::new());
    let mut alice_client = member_with_packages(&server, &alice).await;
    let mut client = member_with_packages(&server, &mallory).await;
    let entry = alice_client
        .entry(alice.signer(), Change::Leave(pb::Leave {}))
        .await;
    alice_client.submit(entry).await.unwrap();

    let devices = [mallory.device.public(), alice.device.public()];
    let entry = client
        .entry(mallory.signer(), lists(listing(&mallory, 2, &devices)))
        .await;
    let refused = client.submit(entry).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted);
}

/// What the server's machine noted is told as it stands now, to the owner
/// of the server's community and to nobody else, and a file that is gone or
/// damaged is no trouble.
#[tokio::test]
async fn only_the_owner_is_told_how_the_machine_is_doing() {
    let folder = media_dir();
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("state");
    let (server, owner, mut at_owner) =
        founded_with(|c| c.host_state = Some(folder.join("state"))).await;
    let ask = || Request::GetHostState(pb::GetHostState {});
    async fn told(client: &mut Client, request: Request) -> pb::HostState {
        match client.request(request).await.unwrap() {
            Reply::HostState(state) => *state,
            other => panic!("unexpected reply {other:?}"),
        }
    }
    let state = told(&mut at_owner, ask()).await;
    assert!(state.now.abs_diff(now()) < 60);
    assert_eq!((state.written, state.stale), (0, false), "no file yet");

    // Put in place as the machine does it.
    let note = |text: &[u8]| {
        std::fs::write(folder.join("new"), text).unwrap();
        std::fs::rename(folder.join("new"), &file).unwrap();
    };
    note(b"format: 1\nwritten: 2026-01-02T03:04:05Z\nrenamed: later\n");
    let state = told(&mut at_owner, ask()).await;
    assert_eq!((state.written, state.stale), (1_767_323_045, true));
    // Of its own disk and the one noted, the server tells the fuller.
    for (percent, least) in [(100, 100), (0, 1)] {
        let written = "9999-01-01T00:00:00Z";
        note(format!("format: 1\nwritten: {written}\ndisk-used-percent: {percent}\n").as_bytes());
        assert!(told(&mut at_owner, ask()).await.disk_used_percent >= least);
    }
    note(&[0xff; 100_000]);
    assert_eq!(told(&mut at_owner, ask()).await.written, 0);

    let entry = at_owner.entry(owner.signer(), invite(b"welcome")).await;
    at_owner.submit(entry).await.unwrap();
    let (alice, stranger) = (Person::new(), Person::new());
    let (mut at_alice, _) = Client::login(&server, &alice).await;
    let entry = at_alice
        .entry(alice.signer(), join(&alice, b"welcome"))
        .await;
    at_alice.submit(entry).await.unwrap();
    // The owner of a conversation beside the community is nobody here.
    make_home_account(&server, &alice, "alice").await;
    let space = at_alice.create_space(pb::SpaceKind::Group).await.unwrap();
    assert_ne!(space, 0);
    let (mut at_stranger, _) = Client::login(&server, &stranger).await;
    for (client, why) in [
        (&mut at_alice, ErrorCode::NotPermitted),
        (&mut at_stranger, ErrorCode::NotAMember),
    ] {
        let refused = client.request(ask()).await.unwrap_err();
        assert_eq!(code(&refused), why);
    }
    std::fs::remove_dir_all(&folder).unwrap();
}

/// An app put to sleep by its phone answers for its connection and takes in
/// nothing: it is let go, and no longer shown as here.
#[tokio::test]
async fn a_connection_that_takes_in_no_events_is_let_go() {
    let server = TestServer::start_configured(fresh_database().await, |c| {
        c.large_reply_timeout = std::time::Duration::from_secs(1);
    })
    .await;
    let (asleep, awake) = (Person::new(), Person::new());
    let (_sleeping, _) = Client::login(&server, &asleep).await;
    let (mut reading, _) = Client::login(&server, &awake).await;
    // More than the system keeps for a connection.
    for _ in 0..200 {
        for person in [&asleep, &awake] {
            let event = pb::event::Event::Message(pb::StoredMessage {
                envelope: vec![7; 64 * 1024],
                ..Default::default()
            });
            (server.app.events).send(moose_server::Outgoing::to_identity(person.id(), event));
        }
        reading.event().await;
    }
    let here = |p: &Person| server.app.presence.lock().unwrap().contains_key(&p.id());
    let started = std::time::Instant::now();
    while here(&asleep) {
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    // One that takes them in stays.
    assert!(here(&awake));
}

/// Docker ends a server that takes 10 seconds to stop; what it does last is
/// telling the other processes and noting the time.
#[tokio::test]
async fn a_client_that_never_finishes_its_request_does_not_hold_up_the_servers_stop() {
    use tokio::io::AsyncWriteExt as _;
    let (server, _owner, _client) = founded().await;
    let mut slow = tokio::net::TcpStream::connect(server.addr).await.unwrap();
    slow.write_all(b"POST /v1/sealed HTTP/1.1\r\nhost: x\r\ncontent-length: 1000\r\n\r\nbegun")
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let began = std::time::Instant::now();
    server.stop().await;
    assert!(
        began.elapsed() < std::time::Duration::from_secs(8),
        "stopping took {:?}",
        began.elapsed()
    );
}

/// The link the install command showed is all its owner has: only that
/// command makes another, and setting the server up ends it.
#[tokio::test]
async fn a_setup_link_works_after_restarts_until_another_is_made_or_the_server_is_set_up() {
    let server = TestServer::start().await;
    let shown = server.app.community.new_claim_token().await.unwrap();
    let shown = shown.unwrap();
    let server = server.restart().await.restart().await;
    let holds = async |server: &TestServer, token: &str| {
        let community = &server.app.community;
        community.claim_token_matches(token).await.unwrap()
    };
    assert!(holds(&server, &shown).await, "a restart ended it");
    let newer = server.app.community.new_claim_token().await.unwrap();
    let newer = newer.unwrap();
    assert!(!holds(&server, &shown).await, "replaced, and still good");
    let owner = Person::new();
    let (mut client, _) = Client::login(&server, &owner).await;
    client
        .submit_with_token(found(&owner), &shown)
        .await
        .unwrap_err();
    client
        .submit_with_token(found(&owner), &newer)
        .await
        .unwrap();
    assert!(!holds(&server, &newer).await);
    let server = server.restart().await;
    assert_eq!(server.claim_token, None);
    assert!(!holds(&server, &newer).await);
}

/// A few thousand people signing in at once wait seconds for the database,
/// each told of all the others meanwhile. One closed for falling behind
/// would only come again.
#[tokio::test]
async fn a_connection_that_waits_for_the_database_misses_no_event_and_stays_open() {
    const EVENTS: u64 = 5_000;
    let (server, owner, mut client) = founded().await;
    let general = Change::CreateChannel(pb::CreateChannel {
        name: "general".into(),
        ..Default::default()
    });
    let general = client.entry(owner.signer(), general).await;
    client.submit(general).await.unwrap();
    let tell = async |waiting: &str| {
        let sql = "SELECT count(*) > 0 FROM pg_stat_activity WHERE datname = current_database()
                     AND wait_event_type = 'Lock' AND query LIKE $1";
        while !sqlx::query_scalar::<_, bool>(sql)
            .bind(format!("%{waiting}%"))
            .fetch_one(&server.pool)
            .await
            .unwrap()
        {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        for id in 1..=EVENTS {
            let event = pb::StoredMessage {
                id,
                ..Default::default()
            };
            let event = pb::event::Event::Message(event);
            let out = moose_server::Outgoing::to_identity(owner.id(), event);
            server.app.events.send(out);
            if id % 100 == 0 {
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
        }
    };
    let held = async |table: &str| {
        let mut tx = server.pool.begin().await.unwrap();
        let lock = format!("LOCK TABLE {table} IN ACCESS EXCLUSIVE MODE");
        sqlx::query(sqlx::AssertSqlSafe(lock))
            .execute(&mut *tx)
            .await
            .unwrap();
        tx
    };
    let all_told = async |client: &mut Client| {
        for id in 1..=EVENTS {
            let told = client.event_where(|e| match e {
                pb::event::Event::Message(m) => Some(m.id),
                _ => None,
            });
            assert_eq!(told.await, id);
        }
    };
    // As it asks for something.
    let tx = held("messages").await;
    let ask = Request::GetHistory(pb::GetHistory {
        channel: 1,
        ..Default::default()
    });
    let (_, ()) = tokio::join!(client.request(ask), async {
        tell("FROM messages m").await;
        tx.commit().await.unwrap();
    });
    all_told(&mut client).await;
    drop(client);
    // As it signs in.
    let tx = held("key_packages").await;
    let ((mut client, _), ()) = tokio::join!(Client::login(&server, &owner), async {
        tell("key_packages").await;
        tx.commit().await.unwrap();
    });
    all_told(&mut client).await;
}
