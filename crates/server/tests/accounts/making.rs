//! Who may make an account here, and what one is made of.

use super::*;

const AGAIN: &str = "You already have an account here. Sign in to it instead.";

fn open() -> Value {
    json!({ "open": true })
}

async fn open_server() -> TestServer {
    server_with(|c| c.open_signup = true).await
}

#[tokio::test]
async fn the_setup_link_makes_an_account() {
    let server = server().await;
    let http = Http::new(&server);
    let (alice, token) = register(&http, "Alice", "pw", claim(&server)).await;

    // The name is stored in its canonical form.
    let me = http.get_as("/v1/account/me", &token).await;
    assert_eq!(me.status, 200);
    assert_eq!(me.body["name"], "alice");
    assert_eq!(me.body["account"], b64(alice.id().to_vec()));

    let wrong = password_login(&http, "alice", "no").await;
    assert_eq!(refusal(&wrong), (401, "BAD_SIGNATURE"));
    let shown = password_login(&http, "alice", "pw").await;
    assert_eq!(shown.status, 200, "{shown:?}");
    assert_eq!(shown.body["name"], "alice");
    assert_eq!(shown.body["account"], b64(alice.id().to_vec()));
    let again = session(&http, &alice).await;
    assert_eq!(home::me(&http, &again).await, 200);
}

#[tokio::test]
async fn the_setup_link_makes_only_the_first_account() {
    let server = server().await;
    let http = Http::new(&server);
    register(&http, "owner", "pw-owner-1", claim(&server)).await;
    let second = register_refused(&http, "mallory", "pw", claim(&server)).await;
    assert_eq!(refusal(&second), (403, "NOT_PERMITTED"));
}

#[tokio::test]
async fn an_account_needs_an_invite_or_the_setup_link() {
    let (server, _, _) = founded_with_invite(b"welcome", 0).await;
    let http = Http::new(&server);
    let none = register_refused(&http, "bob", "pw", json!({})).await;
    assert_eq!(refusal(&none), (403, "NOT_PERMITTED"));
    let wrong = register_refused(&http, "bob", "pw", invited(b"nope")).await;
    assert_eq!(refusal(&wrong), (403, "NOT_FOUND"));
    // Founding deleted the claim token.
    let stale = register_refused(&http, "bob", "pw", claim(&server)).await;
    assert_eq!(stale.status, 403);
    register(&http, "bob", "pw", invited(b"welcome")).await;
}

#[tokio::test]
async fn an_invite_makes_no_more_accounts_than_it_has_uses() {
    let (server, _, _) = founded_with_invite(b"two", 2).await;
    let http = Http::new(&server);
    for name in ["bob", "carol"] {
        register(&http, name, "pw", invited(b"two")).await;
    }
    let third = register_refused(&http, "dave", "pw", invited(b"two")).await;
    assert_eq!(refusal(&third), (403, "NOT_PERMITTED"));
}

#[tokio::test]
async fn a_taken_name_is_refused_in_any_letter_case() {
    let (server, _, _) = founded_with_invite(b"welcome", 0).await;
    let http = Http::new(&server);
    register(&http, "bob", "pw", invited(b"welcome")).await;
    let again = register_refused(&http, "BOB", "pw", invited(b"welcome")).await;
    assert_eq!(refusal(&again), (409, "ENTRY_REFUSED"));
}

/// Somebody new who registers as "owner" under the setup link.
async fn registering(http: &Http, server: &TestServer) -> Registering {
    Registering::begin(http, "owner", "pw", claim(server))
        .await
        .unwrap_or_else(|refused| panic!("{refused:?}"))
}

#[tokio::test]
async fn a_ceremony_finishes_once() {
    let server = server().await;
    let http = Http::new(&server);
    let owner = registering(&http, &server).await;
    let account = new_account(&owner.person());
    let first = owner.finish(&http, account.clone()).await;
    assert_eq!(first.status, 200, "{first:?}");
    let second = owner.finish(&http, account).await;
    assert_eq!(refusal(&second), (400, "NOT_FOUND"));
}

#[tokio::test]
async fn an_expired_ceremony_cannot_finish() {
    let server = server().await;
    let http = Http::new(&server);
    let owner = registering(&http, &server).await;
    sql(
        &server,
        "UPDATE ceremonies SET expires_at = now() - interval '1 second'",
    )
    .await;
    let late = owner.finish(&http, new_account(&owner.person())).await;
    assert_eq!(refusal(&late), (400, "NOT_FOUND"));
}

#[tokio::test]
async fn a_ceremony_finishes_only_at_its_own_endpoint() {
    let server = server().await;
    let http = Http::new(&server);
    let (ceremony, _) = challenge(&http).await;
    let body = json!({ "ceremony": ceremony, "finalization": b64(other_finalization()) });
    let misused = http.post("/v1/account/password/login/finish", body).await;
    assert_eq!(refusal(&misused), (400, "NOT_FOUND"));
}

/// The first step names the account it is for, holds what came with it, and
/// is one that the rules allow.
#[tokio::test]
async fn an_account_s_first_step_says_what_it_is_made_of() {
    let server = server().await;
    let http = Http::new(&server);
    let refused = async |what: &str, change: &dyn Fn(&Registering, &mut Value)| {
        let owner = registering(&http, &server).await;
        let mut account = new_account(&owner.person());
        change(&owner, &mut account);
        let refused = owner.finish(&http, account).await;
        assert_eq!(refusal(&refused), (400, "MALFORMED"), "{what}");
        refused.body["message"].as_str().unwrap().to_string()
    };
    let said = refused("another name", &|owner, account| {
        let other = owner.entered.person("other", now());
        *account = new_account(&other);
    });
    assert_eq!(said.await, "The account's first step must name owner.");
    let said = refused("a bot's", &|_, account| {
        account["steps"] = json!(steps_of(&Person::bot(), 0));
    });
    assert_eq!(said.await, "The account's first step must name owner.");
    let unfit = "The password and the wrapped keys aren't those that the account's step names.";
    let said = refused("another password", &|_, account| {
        let other = entered_alone("another").person("owner", now());
        *account = new_account(&other);
    });
    assert_eq!(said.await, unfit);
    let said = refused("another wrap", &|_, account| {
        account["wraps"]["recovery"] = json!(b64("another"));
    });
    assert_eq!(said.await, unfit);
    refused("no wrap", &|_, account| {
        account["wraps"].as_object_mut().unwrap().remove("recovery");
    })
    .await;
    refused("no steps", &|_, account| account["steps"] = json!("")).await;
    let said = refused("a piece twice", &|_, account| {
        account["vault"] = json!([piece("a"), piece("a")]);
    });
    assert_eq!(said.await, "Each piece of the vault is named once.");
    assert!(chain_held_by_anyone(&server).await.is_empty());

    let owner = registering(&http, &server).await;
    let made = owner.finish(&http, new_account(&owner.person())).await;
    assert_eq!(made.status, 200, "{made:?}");
}

/// The accounts whose chain the server holds.
async fn chain_held_by_anyone(server: &TestServer) -> Vec<Vec<u8>> {
    sqlx::query_scalar("SELECT account FROM account_chains")
        .fetch_all(&server.pool)
        .await
        .unwrap()
}

/// Starts a registration for each of `names`, then sends every finish at once.
async fn register_at_once(http: &Http, names: &[&str], admission: Value) -> Vec<u16> {
    let mut begun = Vec::new();
    for name in names {
        let begins = Registering::begin(http, name, "pw", admission.clone()).await;
        begun.push(begins.unwrap_or_else(|refused| panic!("{refused:?}")));
    }
    let sends = begun.iter().map(|new| async {
        let account = new_account(&new.person());
        new.finish(http, account).await.status
    });
    futures_util::future::join_all(sends).await
}

fn count(statuses: &[u16], of: u16) -> usize {
    statuses.iter().filter(|s| **s == of).count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_setup_links_make_one_account() {
    let server = server().await;
    let http = Http::new(&server);
    let names = ["a1", "a2", "a3", "a4", "a5", "a6"];
    let statuses = register_at_once(&http, &names, claim(&server)).await;
    assert_eq!(count(&statuses, 200), 1, "{statuses:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_registrations_respect_an_invites_uses() {
    let (server, _, _) = founded_with_invite(b"once", 1).await;
    let http = Http::new(&server);
    let names = ["b1", "b2", "b3", "b4", "b5", "b6"];
    let statuses = register_at_once(&http, &names, invited(b"once")).await;
    assert_eq!(count(&statuses, 200), 1, "{statuses:?}");
}

/// An account made with a member's invite counts as one who joined by it,
/// whether or not it ever joins, and not once more when it does.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn accounts_made_with_a_members_invites_count_as_who_they_brought() {
    let (server, _, _) = founded_with_invite(b"welcome", 0).await;
    let mallory = Person::new();
    let (mut theirs, _) = Client::login(&server, &mallory).await;
    for change in [join(&mallory, b"welcome"), invite(b"mine")] {
        let entry = theirs.entry(mallory.signer(), change).await;
        theirs.submit(entry).await.unwrap();
    }
    let http = Http::new(&server);
    let names: Vec<String> = (0..14).map(|n| format!("made{n}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let statuses = register_at_once(&http, &names, invited(b"mine")).await;
    let counted = (count(&statuses, 200), count(&statuses, 429));
    assert_eq!(counted, (10, 4), "{statuses:?}");
    let another = register_refused(&http, "another", "pw", invited(b"mine")).await;
    assert_eq!(another.status, 429);

    // Nobody else joins by it today, but for those ten.
    let (carol, made) = (Person::new(), Person::new());
    make_home_account(&server, &made, "made").await;
    sql(
        &server,
        "UPDATE account_admissions SET name = 'made'
         WHERE name = (SELECT min(name) FROM account_admissions)",
    )
    .await;
    for (person, comes) in [(&carol, false), (&made, true)] {
        let (mut client, _) = Client::login(&server, person).await;
        let preview = Request::PreviewInvite(pb::PreviewInvite {
            code_hash: invite_code_hash(b"mine").to_vec(),
        });
        assert_eq!(client.request(preview).await.is_ok(), comes);
        let entry = client.entry(person.signer(), join(person, b"mine")).await;
        assert_eq!(client.submit(entry).await.is_ok(), comes);
    }
}

#[tokio::test]
async fn an_invite_shows_its_community_before_sign_up_and_a_wrong_one_is_refused() {
    let (server, _owner, _client) = founded_with_invite(b"preview code", 0).await;
    let http = Http::new(&server);

    let good = http.post("/v1/invite", invited(b"preview code")).await;
    assert_eq!(good.status, 200, "{good:?}");
    // Founded by hand, unsealed: no sealed name.
    assert_eq!(
        good.body,
        json!({ "name": "Friends", "member_count": 1, "sealed_name": "", "names_steps": [] })
    );

    let wrong = http.post("/v1/invite", invited(b"another code")).await;
    assert_eq!(wrong.status, 403, "{wrong:?}");
    assert!(wrong.body.get("name").is_none());

    let malformed = json!({ "invite_code": "not base64!" });
    let malformed = http.post("/v1/invite", malformed).await;
    assert_eq!(malformed.status, 400, "{malformed:?}");
}

#[tokio::test]
async fn an_invite_named_by_its_code_hash_shows_its_community_but_makes_no_account() {
    let (server, _owner, _client) = founded_with_invite(b"hashed code", 1).await;
    let http = Http::new(&server);
    let by_hash = json!({ "invite_code_hash": b64(invite_code_hash(b"hashed code")) });
    let preview = http.post("/v1/invite", by_hash.clone()).await;
    assert_eq!(preview.status, 200, "{preview:?}");
    assert_eq!(preview.body["name"], "Friends");
    let short = json!({ "invite_code_hash": b64([1u8; 31]) });
    let short = http.post("/v1/invite", short).await;
    assert_eq!(short.status, 400, "{short:?}");

    // Every reader of the log holds the hash, so it admits no one.
    let refused = register_refused(&http, "bob", "pw", by_hash).await;
    assert_eq!(refusal(&refused), (403, "NOT_PERMITTED"));
    register(&http, "bob", "pw", invited(b"hashed code")).await;
}

/// The apps' first page asks whether a server is there before it opens it.
#[tokio::test]
async fn a_page_at_another_origin_reads_the_servers_card_and_nothing_else() {
    let (server, _owner, _client) = founded_with_invite(b"preview code", 0).await;
    let http = Http::new(&server);
    for (path, open) in [
        ("/.well-known/moose/server", true),
        ("/.well-known/moose/account/AAAA", false),
        ("/.well-known/moose/profile/AAAA", false),
        ("/v1/signup", false),
    ] {
        let asked = http.client.get(http.url(path));
        let asked = asked.header("origin", "https://a.example");
        let answer = asked.send().await.unwrap();
        let allowed = answer.headers().get("access-control-allow-origin");
        let allowed = allowed.map(|v| v.to_str().unwrap());
        assert_eq!(allowed, open.then_some("*"), "{path}");
    }
}

#[tokio::test]
async fn a_conversation_invite_neither_makes_an_account_nor_shows_the_conversation() {
    let (server, owner, mut client) = founded_with_invite(b"welcome", 0).await;
    make_home_account(&server, &owner, "owner").await;
    let space = client.create_space(pb::SpaceKind::Group).await.unwrap();
    client.open_space(space).await.unwrap();
    client
        .submit(found_conversation(&owner, pb::SpaceKind::Group))
        .await
        .unwrap();
    let bob = Person::new();
    let entry = client
        .entry(owner.signer(), invite_for(b"for-bob", &bob))
        .await;
    client.submit(entry).await.unwrap();

    let http = Http::new(&server);
    let preview = http.post("/v1/invite", invited(b"for-bob")).await;
    assert_eq!(preview.status, 403, "{preview:?}");
    let made = register_refused(&http, "bob", "pw", invited(b"for-bob")).await;
    assert_eq!(refusal(&made), (403, "NOT_FOUND"));
}

/// Not even by the one it names: whoever registers is somebody new.
#[tokio::test]
async fn a_community_invite_naming_someone_makes_no_account() {
    let (server, owner, mut client) = founded_with_invite(b"welcome", 0).await;
    let entry = client
        .entry(owner.signer(), invite_for(b"bound", &Person::new()))
        .await;
    client.submit(entry).await.unwrap();
    let http = Http::new(&server);
    let made = register_refused(&http, "eve", "pw", invited(b"bound")).await;
    assert_eq!(refusal(&made), (403, "NOT_PERMITTED"));
}

async fn is_open(http: &Http) -> Value {
    let reply = http.client.get(http.url("/v1/signup")).send().await;
    reply.unwrap().json::<Value>().await.unwrap()["open"].clone()
}

#[tokio::test]
async fn open_sign_up_makes_accounts_without_an_invite_only_where_turned_on() {
    // Off by default: no invite, no account.
    let (closed, _, _) = founded_with_invite(b"x", 0).await;
    let http = Http::new(&closed);
    assert_eq!(is_open(&http).await, false);
    let refused = register_refused(&http, "bob", "pw", open()).await;
    assert_eq!(refusal(&refused), (403, "NOT_PERMITTED"));

    let server = open_server().await;
    let http = Http::new(&server);
    // Until the owner claims the server, nobody else takes it.
    assert_eq!(is_open(&http).await, false);
    let early = register_refused(&http, "bob", "pw", open()).await;
    assert_eq!(refusal(&early), (403, "NOT_PERMITTED"));
    register(&http, "owner", "pw", claim(&server)).await;
    assert_eq!(is_open(&http).await, true);

    for name in ["bob", "carol", "dave"] {
        register(&http, name, "pw", open()).await;
        // A taken name costs no sign-up.
        let taken = register_refused(&http, name, "pw", open()).await;
        assert_eq!(taken.status, 409);
    }
    // Kept apart from those an invite or the setup link made, as they
    // count as members when connecting only once they join.
    let opened: Vec<(String, bool)> =
        sqlx::query_as("SELECT name, open_signup FROM home_accounts ORDER BY name")
            .fetch_all(&server.pool)
            .await
            .unwrap();
    let by = |name: &str, open: bool| (name.to_string(), open);
    assert_eq!(
        opened,
        [
            by("bob", true),
            by("carol", true),
            by("dave", true),
            by("owner", false)
        ]
    );
    let limited = register_refused(&http, "erin", "pw", open()).await;
    assert_eq!(refusal(&limited), (429, "RATE_LIMITED"));
}

#[tokio::test]
async fn someone_who_has_an_account_here_makes_no_other_under_any_name() {
    let server = open_server().await;
    let http = Http::new(&server);
    register(&http, "owner", "pw", claim(&server)).await;
    let (bob, _) = register(&http, "bob", "pw", open()).await;
    let second = Registering::begin(&http, "bob2", "pw", open()).await;
    let second = second.unwrap_or_else(|refused| panic!("{refused:?}"));
    let refused = second.finish(&http, new_account(&bob)).await;
    assert_eq!(refused.status, 403);
    assert_eq!(refused.body["message"], AGAIN);
}
