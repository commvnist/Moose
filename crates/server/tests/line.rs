//! The line (`/v1/line`): a connection that says no account, paid for by a pass
//! that names nobody, on which conversations are opened by what each one's key
//! signed.

mod common;

use common::line::{Challenge, line_pass, opened_by};
use common::tokens::{Class, asked_tokens, fetch_tokens, payment, post_to};
use common::*;
use moose_server::operator;
use pb::event::Event;
use pb::space_closed::Why;

/// A founded server, and a group conversation of Alice and Bob there, both with
/// an account.
struct Scene {
    server: TestServer,
    alice: Person,
    a: Client,
    bob: Person,
    b: Client,
    space: u64,
}

async fn scene() -> Scene {
    let (server, alice, mut a) = founded().await;
    make_home_account(&server, &alice, "alice").await;
    let bob = Person::new();
    make_home_account(&server, &bob, "bob").await;
    let space = conversation(&mut a, &alice).await;
    let entry = a.entry(alice.signer(), invite_for(b"for-bob", &bob)).await;
    a.submit(entry).await.unwrap();
    let (mut b, _) = Client::login(&server, &bob).await;
    b.open_space(space).await.unwrap();
    let entry = b.entry(bob.signer(), join(&bob, b"for-bob")).await;
    b.submit(entry).await.unwrap();
    b.space = 0;
    Scene {
        server,
        alice,
        a,
        bob,
        b,
        space,
    }
}

/// A group conversation that `who` founds, open at `client`.
async fn conversation(client: &mut Client, who: &Person) -> u64 {
    client.space = 0;
    let space = client.create_space(pb::SpaceKind::Group).await.unwrap();
    client.open_space(space).await.unwrap();
    let found = found_conversation(who, pb::SpaceKind::Group);
    client.submit(found).await.unwrap();
    space
}

impl Scene {
    /// Bob's line with the conversation open.
    async fn bobs_line(&mut self) -> (Client, Challenge) {
        let (mut line, challenge) = Client::line(&self.server, &mut self.b).await;
        self.opens(&mut line, &challenge).await;
        (line, challenge)
    }

    /// Bob opens the conversation on `line`.
    async fn opens(&self, line: &mut Client, challenge: &Challenge) {
        let mine = opened_by(challenge, self.space, &self.bob.id(), &self.bob.device);
        let opened = line.open_on_line(vec![mine]).await.unwrap();
        assert!(opened[0].as_ref().unwrap().member);
    }

    /// Alice changes something in the conversation; its entry's number.
    async fn something_happens(&mut self) -> u64 {
        let create = Change::CreateChannel(pb::CreateChannel {
            name: "another".into(),
            ..Default::default()
        });
        let entry = self.a.entry(self.alice.signer(), create).await;
        self.a.submit(entry).await.unwrap().sequence
    }

    /// Somebody else here is suspended, which ends everybody's passes.
    async fn somebody_is_suspended(&self, name: &str) {
        make_home_account(&self.server, &Person::new(), name).await;
        operator::suspend(&self.server.pool, name).await.unwrap();
    }

    async fn number(&self) -> i64 {
        sqlx::query_scalar("SELECT number FROM tokens_ended WHERE id = 2")
            .fetch_one(&self.server.pool)
            .await
            .unwrap()
    }
}

fn head() -> Request {
    Request::GetHead(pb::GetHead::default())
}

fn of_entry(e: Event) -> Option<Signed> {
    match e {
        Event::EntryAppended(entry) => Some(entry),
        _ => None,
    }
}

async fn is_old(line: &mut Client) {
    assert!(matches!(line.line_says().await, (0, Frame::LineOld(_))));
}

async fn closes_space(line: &mut Client, space: u64, why: Why) {
    let closed = pb::SpaceClosed { why: why.into() };
    assert_eq!(line.line_says().await, (space, Frame::SpaceClosed(closed)));
}

fn refused<T: std::fmt::Debug>(answer: Result<T, pb::Error>) -> ErrorCode {
    code(&answer.unwrap_err())
}

/// Waits until `line` counts as this, as what others do reaches it in a moment.
async fn until(what: impl Fn() -> bool) {
    let over = async {
        while !what() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let over = tokio::time::timeout(Duration::from_secs(20), over).await;
    over.expect("it comes to that");
}

// -- The pass ---------------------------------------------------------------

#[tokio::test]
async fn line_needs_a_pass() {
    let mut s = scene().await;
    // Nothing else is answered before one.
    for request in [head(), Request::OpenSpaces(Default::default())] {
        let mut line = Client::line_with(&s.server, &[]).await;
        assert_eq!(
            refused(line.ask(request).await),
            ErrorCode::NotAuthenticated
        );
        assert!(line.closes().await);
    }
    let pass = line_pass(&mut s.b).await.unwrap();
    // One of another class, one nobody gave out, one for another hour or after
    // another rise, and none.
    let (answer, talk) = fetch_tokens(&mut s.b, &[(Class::Talk, 0, 1)]).await;
    let mut forged = pass.clone();
    forged.tokens[0].output[0] ^= 1;
    let sooner = pb::TokenPayment {
        period: pass.period + 1,
        ..pass.clone()
    };
    let later = pb::TokenPayment {
        ended: pass.ended + 1,
        ..pass.clone()
    };
    let none = pb::TokenPayment {
        tokens: vec![],
        ..pass.clone()
    };
    for (wrong, why) in [
        (payment(&answer, &talk[0]), ErrorCode::NotPermitted),
        (forged, ErrorCode::NotPermitted),
        (sooner, ErrorCode::StaleToken),
        (later, ErrorCode::StaleToken),
        (none, ErrorCode::Malformed),
    ] {
        let mut line = Client::line_with(&s.server, &[]).await;
        assert_eq!(refused(line.show(wrong).await), why);
        assert!(line.closes().await);
    }
    let mut line = Client::line_with(&s.server, &[]).await;
    let (challenge, name) = line.show(pass.clone()).await.unwrap();
    assert_eq!((challenge.len(), name.as_str()), (32, DOMAIN));
    // It doesn't open the other connection, nor does that one's sign-in this.
    assert_eq!(
        refused(
            s.b.ask(Request::OpenLine(pb::OpenLine { pass: Some(pass) }))
                .await
        ),
        ErrorCode::Malformed
    );
}

/// One pass keeps one line: shown again, as after a connection that dropped
/// without a word, the older one goes.
#[tokio::test]
async fn a_pass_shown_twice_closes_the_older_line() {
    let mut s = scene().await;
    let pass = line_pass(&mut s.b).await.unwrap();
    let mut first = Client::line_with(&s.server, &[]).await;
    let of_first = first.show(pass.clone()).await.unwrap();
    s.opens(&mut first, &of_first).await;
    let mut second = Client::line_with(&s.server, &[]).await;
    let of_second = second.show(pass).await.unwrap();
    assert!(first.closes().await);
    assert_ne!(of_first.0, of_second.0);
    s.opens(&mut second, &of_second).await;
    let app = s.server.app.clone();
    until(|| (app.line.passes_shown(), app.line.seats_taken()) == (1, 1)).await;
    drop(second);
    until(|| (app.line.passes_shown(), app.line.seats_taken()) == (0, 0)).await;
}

#[tokio::test]
async fn an_account_gets_so_many_passes_an_hour_and_one_at_a_time() {
    let mut s = scene().await;
    let two = asked_tokens(&mut s.b, &[(Class::Line, 0, 2)]).await;
    assert_eq!(refused(two.map(|_| ())), ErrorCode::Malformed);
    s.a.space = 0;
    let mixed = [(Class::Line, 0, 1), (Class::Upload, 0, 1)];
    let mixed = asked_tokens(&mut s.a, &mixed).await;
    assert_eq!(refused(mixed.map(|_| ())), ErrorCode::Malformed);
    let mut given = 0;
    while line_pass(&mut s.b).await.is_ok() {
        given += 1;
        assert!(given < 100, "no end of passes");
    }
    assert_eq!(given, 32);
    // Another account's are its own.
    line_pass(&mut s.a).await.unwrap();
}

/// Who came for conversations alone is no member, and talks as well.
#[tokio::test]
async fn whoever_has_an_account_gets_what_a_line_needs_and_a_bot_nothing() {
    let (server, owner, mut o) = founded_with(|c| c.bots = true).await;
    let (mut guest, ready) = Client::login(&server, &Person::new()).await;
    assert!(!ready.member);
    line_pass(&mut guest).await.unwrap();
    for class in [
        Class::Talk,
        Class::Begin,
        Class::Inbox,
        Class::Wake,
        Class::ReadTalk,
    ] {
        let (_, tokens) = fetch_tokens(&mut guest, &[(class, 0, 1)]).await;
        assert_eq!(tokens[0].len(), 1, "{class:?}");
    }
    // What is the community's stays its members'.
    let theirs = asked_tokens(&mut guest, &[(Class::Upload, 0, 1)]).await;
    assert_eq!(refused(theirs.map(|_| ())), ErrorCode::NotAMember);

    let bot = Person::bot();
    let steps = bot.state.signed();
    let card = moose_core::community::sign_card(&bot.device, steps, "Weather", [7; 32], &[]);
    let add = Change::AddBot(pb::AddBot {
        card: Some(card),
        grants: vec![],
    });
    let entry = o.approved(&owner, add).await;
    o.submit(entry).await.unwrap();
    let (mut b, _) = Client::login(&server, &bot).await;
    assert_eq!(refused(line_pass(&mut b).await), ErrorCode::NotPermitted);
}

// -- Passes that end --------------------------------------------------------

#[tokio::test]
async fn line_is_silent_after_a_rise_until_renewed() {
    let mut s = scene().await;
    let old = line_pass(&mut s.b).await.unwrap();
    let (mut line, _) = s.bobs_line().await;
    let first = s.something_happens().await;
    assert!(line.event_where(of_entry).await.encode_to_vec().len() > 1);
    let events = s.server.app.events.clone();
    let here = |s: &Scene| events.is_connected(s.space, &s.bob.device.public());
    s.b.space = 0;
    assert!(here(&s));
    s.somebody_is_suspended("eve").await;
    is_old(&mut line).await;
    // His app is told on the connection that says who he is.
    let told = s.b.event_where(|e| match e {
        Event::LinesEnded(t) => Some(t.number),
        _ => None,
    });
    assert_eq!(told.await as i64, s.number().await);

    let meanwhile = s.something_happens().await;
    assert_eq!(meanwhile, first + 1);
    assert_eq!(refused(line.ask(head()).await), ErrorCode::StaleToken);
    line.space = 0;
    assert_eq!(refused(line.ask(head()).await), ErrorCode::StaleToken);
    // Also where the pass it shows was given out before.
    assert_eq!(refused(line.show(old).await), ErrorCode::StaleToken);
    assert_eq!(refused(line.ask(head()).await), ErrorCode::StaleToken);
    assert_eq!(line.events.len(), 0, "{:?}", line.events);

    line.show(line_pass(&mut s.b).await.unwrap()).await.unwrap();
    line.space = s.space;
    let now = line.head().await;
    assert_eq!(now.sequence, meanwhile);
    let after = s.something_happens().await;
    line.event_where(of_entry).await;
    assert_eq!((line.head().await.sequence, line.events.len()), (after, 0));
}

/// What a pass is given out for is over for an account that is, whatever its
/// app goes on holding.
#[tokio::test]
async fn suspended_account_loses_its_line() {
    for deleted in [false, true] {
        let mut s = scene().await;
        let kept = line_pass(&mut s.b).await.unwrap();
        let (mut line, _) = s.bobs_line().await;
        if deleted {
            let here = s.server.app.config.domain.clone();
            let gone = operator::delete(&s.server.pool, &here, "bob", false);
            gone.await.unwrap();
        } else {
            operator::suspend(&s.server.pool, "bob").await.unwrap();
        }
        is_old(&mut line).await;
        assert_eq!(refused(line.ask(head()).await), ErrorCode::StaleToken);
        assert_eq!(
            refused(line.show(kept.clone()).await),
            ErrorCode::StaleToken
        );
        let mut another = Client::line_with(&s.server, &[]).await;
        assert_eq!(refused(another.show(kept).await), ErrorCode::StaleToken);
        assert!(s.b.closes().await, "and gets no other");
    }
}

#[tokio::test]
async fn line_of_a_removed_device_ends() {
    let mut s = scene().await;
    let phone = s.bob.another_device();
    s.b.give_steps(s.bob.account()).await.unwrap();
    let (mut p, _) = Client::login(&s.server, &phone).await;
    let (mut line, _) = Client::line(&s.server, &mut p).await;
    let kept = line_pass(&mut p).await.unwrap();
    // More that only adds one ends nothing.
    let before = s.number().await;
    s.bob.add_device();
    s.b.give_steps(s.bob.account()).await.unwrap();
    assert_eq!(s.number().await, before);

    s.bob.remove(&phone.device.public());
    s.b.give_steps(s.bob.account()).await.unwrap();
    assert_eq!(s.number().await, before + 1);
    is_old(&mut line).await;
    assert_eq!(refused(line.show(kept).await), ErrorCode::StaleToken);
    assert!(p.closes().await);
}

/// What the log of the community says of somebody's rights ends its tokens, and
/// no conversation.
#[tokio::test]
async fn role_change_leaves_lines_alone() {
    let mut s = scene().await;
    let (mut line, _) = s.bobs_line().await;
    let (mut c, before) = Client::login(&s.server, &s.alice).await;
    let create = Change::CreateRole(pb::CreateRole {
        name: "helpers".into(),
        ..Default::default()
    });
    let entry = c.approved(&s.alice, create).await;
    let role = c.submit(entry).await.unwrap().sequence;
    for roles in [vec![role], vec![]] {
        let set = Change::SetMemberRoles(pb::SetMemberRoles {
            member: s.alice.id().to_vec(),
            roles,
            ..Default::default()
        });
        let entry = c.approved(&s.alice, set).await;
        c.submit(entry).await.unwrap();
    }
    let (_, after) = Client::login(&s.server, &s.alice).await;
    assert_eq!(after.lines_ended, before.lines_ended);
    s.something_happens().await;
    line.event_where(of_entry).await;
    line.ask(head()).await.unwrap();
    assert!(line.line_said.is_empty());
}

/// Each rise has every app fetch a pass, so the devices one account goes on
/// taking off end lines five times a day, and all suspensions 24 times. Past
/// that the next one waits, and a pass ends with its hour.
#[tokio::test]
async fn lines_end_so_often_a_day_and_no_more() {
    let mut s = scene().await;
    let lost: Vec<_> = (0..6).map(|_| s.bob.add_device().public()).collect();
    s.b.give_steps(s.bob.account()).await.unwrap();
    let before = s.number().await;
    for (n, device) in (1..).zip(&lost) {
        s.bob.remove(device);
        s.b.give_steps(s.bob.account()).await.unwrap();
        assert_eq!(s.number().await - before, n.min(5));
    }
    let owed = async || -> bool {
        sqlx::query_scalar("SELECT owed_since IS NOT NULL FROM tokens_ended WHERE id = 2")
            .fetch_one(&s.server.pool)
            .await
            .unwrap()
    };
    assert!(!owed().await, "his own are owed nothing");
    for n in 6..=24 {
        s.somebody_is_suspended(&format!("mallory{n}")).await;
        assert_eq!(s.number().await - before, n);
        assert!(!owed().await);
    }
    s.somebody_is_suspended("mallory").await;
    assert_eq!(s.number().await - before, 24);
    assert!(owed().await);
    // As soon as it may.
    sqlx::query("UPDATE tokens_ended SET raised_at = raised_at[2:] WHERE id = 2")
        .execute(&s.server.pool)
        .await
        .unwrap();
    moose_server::delivery::raise_owed(&s.server.pool)
        .await
        .unwrap();
    assert_eq!(s.number().await - before, 25);
    assert!(!owed().await);
}

// -- Opening conversations --------------------------------------------------

#[tokio::test]
async fn space_needs_its_keys_signature() {
    let mut s = scene().await;
    let (me, device) = (s.bob.id(), same_key(&s.bob.device));
    let (_other, of_other) = Client::line(&s.server, &mut s.b).await;
    let (mut line, mine) = Client::line(&s.server, &mut s.b).await;
    let hers = conversation(&mut s.a, &s.alice).await;
    let by = |challenge: &Challenge, space| opened_by(challenge, space, &me, &device);
    let for_another = |change: fn(&mut pb::OpenedBy, u64)| {
        let mut asked = by(&mine, s.space);
        change(&mut asked, hers);
        asked
    };
    let elsewhere = (mine.0.clone(), "elsewhere.example".to_string());
    let stranger = SigningKey::generate();
    let wrong = vec![
        // Signed for another line, as whoever it was shown to could replay it,
        // and for another server.
        by(&of_other, s.space),
        by(&elsewhere, s.space),
        // Signed for this space and shown for hers.
        for_another(|asked, hers| asked.space = hers),
        for_another(|asked, _| asked.signature = Some(Signed::default())),
        pb::OpenedBy {
            member: s.alice.id().to_vec(),
            ..by(&mine, s.space)
        },
        pb::OpenedBy {
            device_key: s.alice.device.public().to_vec(),
            ..by(&mine, s.space)
        },
        // A key of her account, signed for by his.
        pb::OpenedBy {
            signature: by(&mine, s.space).signature,
            ..opened_by(&mine, s.space, &me, &stranger)
        },
    ];
    for (n, opened) in (0..).zip(line.open_on_line(wrong).await.unwrap()) {
        assert_eq!(refused(opened), ErrorCode::BadSignature, "{n}");
    }
    // A key the space doesn't list, a member it has for another's key, one it
    // doesn't have, and a space that isn't there, told alike.
    let unlisted = vec![
        opened_by(&mine, s.space, &me, &stranger),
        opened_by(&mine, s.space, &s.alice.id(), &device),
        by(&mine, hers),
        by(&mine, 999_999),
        by(&mine, 0),
    ];
    let mut told = Vec::new();
    for opened in line.open_on_line(unlisted).await.unwrap() {
        let refused = opened.unwrap_err();
        // Each has a number of its own in the server's log.
        told.push(pb::Error {
            reference: String::new(),
            ..refused
        });
    }
    assert_eq!(code(&told[0]), ErrorCode::NotFound);
    assert!(told.iter().all(|e| *e == told[0]), "{told:?}");
    // Nor is any of them reached now.
    for space in [s.space, hers, 999_999] {
        line.space = space;
        assert_eq!(refused(line.ask(head()).await), ErrorCode::NotFound);
    }
    s.opens(&mut line, &mine).await;
    line.ask(head()).await.unwrap();
}

/// A key is in a space on one line at a time, and the older is told. Another
/// device, and the connection that says who it is, go on.
#[tokio::test]
async fn newer_line_takes_over() {
    let mut s = scene().await;
    let (mut old, challenge) = s.bobs_line().await;
    let (mut hers, hers_signs) = Client::line(&s.server, &mut s.b).await;
    let she = opened_by(&hers_signs, s.space, &s.alice.id(), &s.alice.device);
    hers.open_on_line(vec![she])
        .await
        .unwrap()
        .remove(0)
        .unwrap();
    let (mut new, _) = s.bobs_line().await;
    closes_space(&mut old, s.space, Why::Taken).await;
    assert_eq!(refused(old.ask(head()).await), ErrorCode::NotFound);
    s.something_happens().await;
    new.event_where(of_entry).await;
    hers.event_where(of_entry).await;
    assert!(old.events.is_empty());
    // It takes it back; and opened twice on one line it stays open.
    s.opens(&mut old, &challenge).await;
    closes_space(&mut new, s.space, Why::Taken).await;
    s.opens(&mut old, &challenge).await;
    old.ask(head()).await.unwrap();
    s.something_happens().await;
    old.event_where(of_entry).await;
    assert!(old.line_said.is_empty());
}

#[tokio::test]
async fn a_key_taken_out_of_a_conversation_is_told_so_and_nothing_after() {
    let mut s = scene().await;
    let (mut line, challenge) = s.bobs_line().await;
    let kick = Change::Kick(pb::Kick {
        member: s.bob.id().to_vec(),
        ..Default::default()
    });
    let entry = s.a.approved(&s.alice, kick).await;
    s.a.submit(entry).await.unwrap();
    line.event_where(of_entry).await;
    closes_space(&mut line, s.space, Why::Gone).await;
    s.something_happens().await;
    assert_eq!(refused(line.ask(head()).await), ErrorCode::NotFound);
    let again = opened_by(&challenge, s.space, &s.bob.id(), &s.bob.device);
    let again = line.open_on_line(vec![again]).await.unwrap().remove(0);
    assert_eq!(refused(again), ErrorCode::NotFound);
    assert!(line.events.is_empty());
}

#[tokio::test]
async fn a_line_opens_only_so_much_at_once() {
    let mut s = scene().await;
    let (mut line, challenge) = s.bobs_line().await;
    let one = opened_by(&challenge, s.space, &s.bob.id(), &s.bob.device);
    for count in [0, 201] {
        let many = line.open_on_line(vec![one.clone(); count]).await;
        assert_eq!(refused(many), ErrorCode::Malformed, "{count}");
    }
    // A thousand at once, and then twenty a second.
    let mut opened = 0;
    let refused = loop {
        match line.open_on_line(vec![one.clone(); 200]).await {
            Ok(all) => opened += all.len(),
            Err(e) => break e,
        }
        assert!(opened < 3_000, "no end of them");
    };
    assert_eq!(code(&refused), ErrorCode::RateLimited);
    assert!(opened >= 800, "{opened}");
}

// -- What it is for ---------------------------------------------------------

/// A conversation goes on over a line as over the other connection.
#[tokio::test]
async fn a_conversation_goes_on_over_lines() {
    let mut s = scene().await;
    let channel = s.something_happens().await;
    let (mut hers, challenge) = Client::line(&s.server, &mut s.b).await;
    let she = opened_by(&challenge, s.space, &s.alice.id(), &s.alice.device);
    hers.open_on_line(vec![she])
        .await
        .unwrap()
        .remove(0)
        .unwrap();
    let (mut his, _) = s.bobs_line().await;
    let epoch = start_group(&mut hers, &s.alice, channel).await;
    his.event_where(|e| matches!(e, Event::Commit(_)).then_some(()))
        .await;
    hers.ask(Request::SendMessage(pb::SendMessage {
        channel,
        epoch,
        envelope: vec![1; 64],
        send_id: vec![2; 16],
        ..Default::default()
    }))
    .await
    .unwrap();
    let message = his.event_where(|e| match e {
        Event::Message(m) => Some(m),
        _ => None,
    });
    assert_eq!(message.await.envelope, vec![1; 64]);
}

/// What only an account may ask for is asked for elsewhere, whatever space it
/// names.
#[tokio::test]
async fn what_is_an_accounts_is_not_answered_on_a_line() {
    let mut s = scene().await;
    let (mut line, _) = s.bobs_line().await;
    let account = [
        Request::GetSendTokens(Default::default()),
        Request::CreateSpace(Default::default()),
        Request::GiveSteps(Default::default()),
        Request::OpenSpace(Default::default()),
        Request::Auth(Default::default()),
        Request::SetWake(Default::default()),
        Request::OpenSpaces(Default::default()),
        Request::OpenLine(Default::default()),
    ];
    for request in account {
        for space in [0, s.space] {
            line.space = space;
            let refused = refused(line.ask(request.clone()).await);
            assert_eq!(refused, ErrorCode::Malformed, "{space} {request:?}");
        }
    }
    // A browser can't ping, so it asks for this, and learns nothing.
    line.space = 0;
    let Reply::Head(nothing) = line.ask(head()).await.unwrap() else {
        panic!("expected a head")
    };
    assert_eq!(nothing, pb::Head::default());
    // Nor is a pass for it taken where no connection is.
    let open = Request::OpenLine(Default::default());
    assert!(post_to(s.server.addr, 0, open).await.is_err());
}

/// What a browser may send along by itself changes nothing, and nothing that is
/// written down tells of the line.
#[tokio::test]
async fn nothing_says_whose_a_line_is() {
    let (log, _guard) = Log::kept();
    let mut s = scene().await;
    let hers = conversation(&mut s.a, &s.alice).await;
    let pool = s.server.pool.clone();
    let tables = async || -> String {
        let counts = "SELECT string_agg(relname || ':' ||
                 (xpath('/row/n/text()', query_to_xml('SELECT md5(string_agg(t::text, '''' ORDER BY t::text)) AS n FROM '
                     || quote_ident(relname) || ' t', true, true, '')))[1]::text, ' ' ORDER BY relname)
             FROM pg_class WHERE relkind = 'r' AND relnamespace = 'public'::regnamespace";
        sqlx::query_scalar(counts).fetch_one(&pool).await.unwrap()
    };
    let pass = line_pass(s.signed_in_as_alice()).await.unwrap();
    let before = tables().await;
    log.clear();
    let said = [
        ("cookie", "session=no-such-session"),
        ("authorization", "Bearer no-such-token"),
        ("user-agent", "told-by-the-app"),
    ];
    let mut line = Client::line_with(&s.server, &said).await;
    let challenge = line.show(pass).await.unwrap();
    let both = [s.space, hers]
        .map(|space| opened_by(&challenge, space, &s.alice.id(), &s.alice.device))
        .to_vec();
    for opened in line.open_on_line(both).await.unwrap() {
        let ready = opened.unwrap();
        // What is her account's isn't said here.
        assert_eq!((ready.session.len(), ready.account_number), (0, 0));
        assert!(ready.account_head.is_empty());
    }
    line.ask(head()).await.unwrap();
    assert_eq!(tables().await, before, "something was stored");
    drop(line);
    let app = s.server.app.clone();
    until(|| app.line.seats_taken() == 0).await;
    let logged = log.text();
    for name in said.map(|(_, value)| value) {
        assert!(!logged.contains(name), "{logged}");
    }
    let (key, account) = (s.alice.device.public(), s.alice.id());
    for who in [format!("{key:?}"), format!("{account:?}")] {
        assert!(!logged.contains(&who), "{logged}");
    }
}

impl Scene {
    /// Alice's connection, as it asks for what is her account's.
    fn signed_in_as_alice(&mut self) -> &mut Client {
        self.a.space = 0;
        &mut self.a
    }
}

// -- Too many, and a server that starts again --------------------------------

/// Passes tried from one network run out, and its signed-in connections stay.
#[tokio::test]
async fn a_network_tries_only_so_many_passes() {
    let mut s = scene().await;
    let wrong = pb::TokenPayment {
        tokens: vec![pb::SendToken {
            input: vec![1; 32],
            output: vec![2; 64],
        }],
        ..line_pass(&mut s.b).await.unwrap()
    };
    let mut tried = 0;
    loop {
        let mut line = Client::line_with(&s.server, &[]).await;
        match refused(line.show(wrong.clone()).await) {
            ErrorCode::NotPermitted => tried += 1,
            ErrorCode::RateLimited => break,
            other => panic!("{other:?}"),
        }
        assert!(tried < 600, "no end of them");
    }
    assert!(tried >= 256, "{tried}");
    Client::login(&s.server, &s.bob).await;
}

/// A pass outlives the server's start: no line is counted anywhere but in the
/// process that has it.
#[tokio::test]
async fn a_line_is_opened_again_with_its_pass_after_a_restart() {
    let mut s = scene().await;
    let pass = line_pass(&mut s.b).await.unwrap();
    let mut line = Client::line_with(&s.server, &[]).await;
    let before = line.show(pass.clone()).await.unwrap();
    s.opens(&mut line, &before).await;
    s.server = s.server.restart().await;
    let mut line = Client::line_with(&s.server, &[]).await;
    let after = line.show(pass).await.unwrap();
    // What was signed on the line of before opens nothing here.
    let replayed = opened_by(&before, s.space, &s.bob.id(), &s.bob.device);
    let replayed = line.open_on_line(vec![replayed]).await.unwrap().remove(0);
    assert_eq!(refused(replayed), ErrorCode::BadSignature);
    s.opens(&mut line, &after).await;
    line.ask(head()).await.unwrap();
}
