//! What moderation, a person's own changes and webhook posts ask, tell and
//! keep, through the engine.

use moose_core::keys::{Purpose, SigningKey};
use moose_core::report;
use moose_proto::Message as _;

use crate::engine::tests::{T0, engine};
use crate::messages::moderation::Filing;
use crate::names::names_keys::Read;
use crate::*;

/// What went out and what was told since the last call.
fn went(r: &mut Read) -> (Vec<Request>, Vec<Event>) {
    r.e.pump();
    let (frames, events) = r.e.take();
    let requests = frames
        .iter()
        .filter_map(|f| pb::ClientFrame::decode(f.as_slice()).unwrap().request);
    (requests.collect(), events)
}

fn failed(channel: Id, message: &str) -> Event {
    Event::Failed {
        channel: Some(channel),
        message: message.into(),
        unsent: None,
    }
}

fn history_of(channel: Id, message: u64) -> Request {
    Request::GetHistory(pb::GetHistory {
        channel,
        before: message + 1,
        limit: 1,
        ids: vec![message],
        ..Default::default()
    })
}

fn came(r: &mut Read, messages: Vec<pb::StoredMessage>) {
    let history = |p: &Pending| matches!(p, Pending::ReportMessage(_));
    r.answer(
        history,
        Reply::Messages(pb::Messages {
            messages,
            ..Default::default()
        }),
    );
}

#[test]
fn a_report_is_filed_step_by_step_with_these_requests() {
    let mut r = Read::owned();
    let (ch, now) = (r.channel, r.e.now_ms());
    *r.e.slots_mut().entry(ch).or_default().busy_mut() = true;
    r.e.outbox_mut()
        .queue_mut(ch)
        .push_back(Outgoing::Text(Queued::text("buy now")));
    let head = r.log().head_sequence;
    let (sent, _) = r.send_queued(head).expect("a message");
    r.accept(7, r.e.now());
    went(&mut r);

    let long = "x".repeat(moose_core::report::MAX_COMMENT + 1);
    r.e.report(ch, 7, pb::ReportReason::Spam, &long, now);
    let max = moose_core::report::MAX_COMMENT;
    let too_long = format!("Keep the reason under {max} characters.");
    assert_eq!(went(&mut r), (vec![], vec![failed(ch, &too_long)]));

    let gone = "This message can't be reported from this device: it isn't stored here any more, or this device can't open it.";
    let stored = pb::StoredMessage {
        id: 7,
        channel: ch,
        envelope: sent.envelope.clone(),
        ..Default::default()
    };
    let unreadable = pb::StoredMessage {
        envelope: vec![1, 2, 3],
        ..stored.clone()
    };
    for found in [Vec::new(), vec![unreadable]] {
        r.e.report(ch, 7, pb::ReportReason::Spam, "why", now);
        assert_eq!(went(&mut r), (vec![history_of(ch, 7)], vec![]));
        came(&mut r, found);
        assert_eq!(went(&mut r), (vec![], vec![failed(ch, gone)]));
    }

    let keys_asked = Request::GetReportKeys(pb::GetReportKeys { channel: ch });
    let key = report::report_key(&r.e.keys().device);
    for previous in [false, true] {
        if previous {
            let slot = r.e.slots_mut().get_mut(&ch).unwrap();
            *slot.previous_mut() = slot.group_mut().take();
        }
        r.e.report(ch, 7, pb::ReportReason::Spam, "why", now);
        assert_eq!(went(&mut r), (vec![history_of(ch, 7)], vec![]));
        came(&mut r, vec![stored.clone()]);
        assert_eq!(went(&mut r), (vec![keys_asked.clone()], vec![]));
        let keys = Reply::ReportKeys(pb::ReportKeys {
            keys: vec![key.clone()],
        });
        r.answer(|p| matches!(p, Pending::ReportKeys(..)), keys);
        // The only moderator wrote it.
        let alone = "No moderator but who wrote this message can receive reports here yet, so this wasn't sent.";
        assert_eq!(went(&mut r), (vec![], vec![failed(ch, alone)]));
    }

    let refused = Reply::Error(pb::Error {
        code: ErrorCode::NotFound.into(),
        message: "no".into(),
        ..Default::default()
    });
    r.e.report(ch, 7, pb::ReportReason::Spam, "why", now);
    went(&mut r);
    r.answer(|p| matches!(p, Pending::ReportMessage(_)), refused.clone());
    assert_eq!(went(&mut r), (vec![], vec![failed(ch, "no")]));

    // Nobody here has a key to seal to.
    r.e.report_to(Filing::on(ch), b"?".to_vec(), Vec::new());
    let none = "No moderator here can receive reports yet, so this wasn't sent.";
    assert_eq!(went(&mut r), (vec![], vec![failed(ch, none)]));

    // Who wrote what isn't a sealed message is no one to leave out.
    r.e.report_to(Filing::on(ch), b"?".to_vec(), vec![key]);
    let sent = went(&mut r).0;
    let [Request::SubmitReport(submit)] = sent.as_slice() else {
        panic!("{sent:?}");
    };
    assert_eq!((submit.channel, submit.message), (ch, 1));
    let [copy] = submit.copies.as_slice() else {
        panic!("{submit:?}");
    };
    assert_eq!(copy.device, r.e.keys().device.public().to_vec());
    let body = report::open(&r.e.keys().device, &copy.sealed).unwrap();
    let expected = pb::ReportBody {
        channel: ch,
        message: 1,
        sealed_message: b"?".to_vec(),
        reason: pb::ReportReason::Other.into(),
        comment: String::new(),
    };
    assert_eq!(body, expected);
    let ok = Reply::Ok(Default::default());
    r.answer(|p| matches!(p, Pending::Report { .. }), ok);
    let reported = Event::Reported {
        channel: ch,
        message: 1,
        reached: 1,
        moderators: 1,
    };
    assert_eq!(went(&mut r), (vec![], vec![reported]));
}

#[test]
fn closing_a_report_asks_again_and_else_each_connection_asks_once() {
    let mut r = Read::owned();
    let now = r.e.now_ms();
    let open = Request::GetReports(pb::GetReports { closed: true });
    let key = Request::SetReportKey(pb::SetReportKey {
        key: Some(report::report_key(&r.e.keys().device)),
    });
    went(&mut r);
    r.e.publish_report_key();
    r.e.publish_report_key();
    assert_eq!(went(&mut r).0, std::slice::from_ref(&key));
    r.e.fetch_reports(false);
    r.e.fetch_reports(false);
    assert_eq!(went(&mut r).0, std::slice::from_ref(&open));

    r.e.close_report(3, now);
    assert_eq!(
        went(&mut r).0,
        [Request::CloseReport(pb::CloseReport { id: 3 })]
    );
    let ok = Reply::Ok(Default::default());
    r.answer(|p| matches!(p, Pending::CloseReport), ok);
    assert_eq!(went(&mut r).0, std::slice::from_ref(&open));

    r.e.disconnected();
    r.e.set_signed_in(true);
    went(&mut r);
    r.e.publish_report_key();
    r.e.fetch_reports(false);
    assert_eq!(went(&mut r).0, [key, open]);
}

/// A member with one device, and what that device signs.
struct Author {
    identity: SigningKey,
    device: SigningKey,
}

impl Author {
    fn joins(r: &mut Read) -> Self {
        use moose_core::address::Address;
        use moose_core::identity::{
            DocumentContent, RecoveryKey, issue_device_certificate, sign_document,
        };
        let author = Self {
            identity: SigningKey::generate(),
            device: SigningKey::generate(),
        };
        let certificate = issue_device_certificate(&author.identity, author.device.public(), "", 1);
        let content = DocumentContent {
            recovery: RecoveryKey::generate().public(),
            address: Address::parse("author@home.example").unwrap(),
            display_name: "Author".into(),
            devices: vec![certificate],
            revoked: vec![],
            version: 1,
        };
        let by = r.owner_key();
        let code = author.identity.public().to_vec();
        let invite = pb::CreateInvite {
            code_hash: moose_core::community::invite_code_hash(&code).to_vec(),
            ..Default::default()
        };
        r.write(&by, Change::CreateInvite(invite), None);
        let join = pb::Join {
            invite_code: code,
            identity_document: Some(sign_document(&author.identity, &content)),
            ..Default::default()
        };
        r.write(&author.identity, Change::Join(join), None);
        author
    }

    /// A report `by` filed of `said`, which this member signed.
    fn reported(&self, r: &Read, by: &SigningKey, said: &str) -> pb::Report {
        use moose_core::identity::issue_device_certificate;
        let channel = r.channel;
        let body = pb::SealedBody {
            group_id: channel.to_be_bytes().to_vec(),
            epoch: 3,
            sent_at: 1000,
            content: Some(pb::Content {
                kind: Some(pb::content::Kind::Text(pb::Text {
                    body: said.into(),
                    ..Default::default()
                })),
            }),
            ..Default::default()
        };
        let certificate = issue_device_certificate(&self.identity, self.device.public(), "", 1);
        let sealed = pb::Sealed {
            body: Some(self.device.sign(Purpose::Message, body.encode_to_vec())),
            device_certificate: Some(certificate),
            padding: Vec::new(),
        };
        let (_, seal_key) = report::verify_report_key(&report::report_key(by)).unwrap();
        pb::Report {
            id: 1,
            channel,
            message: 42,
            created_at: 5,
            sealed: report::seal(
                &seal_key,
                &pb::ReportBody {
                    channel,
                    message: 42,
                    sealed_message: sealed.encode_to_vec(),
                    reason: pb::ReportReason::Spam.into(),
                    comment: "look".into(),
                },
            ),
            sender_device: self.device.public().to_vec(),
            epoch: 3,
            ..Default::default()
        }
    }
}

#[test]
fn what_a_moderator_is_shown_of_the_open_reports() {
    let mut r = Read::owned();
    let author = Author::joins(&mut r);
    let mine = Author {
        identity: r.owner_key(),
        device: SigningKey::from_seed(&r.e.keys().device.to_seed()),
    };
    let me = SigningKey::from_seed(&r.e.keys().device.to_seed());
    let by = r.owner_key();
    let kick = pb::Kick {
        member: author.identity.public().to_vec(),
        ..Default::default()
    };
    r.write(&by, Change::Kick(kick), None);
    went(&mut r);

    let plain = author.reported(&r, &me, "buy now");
    // Stored sealed: no sending device is on record.
    let unsent = pb::Report {
        id: 2,
        sender_device: Vec::new(),
        ..plain.clone()
    };
    let unopened = pb::Report {
        id: 3,
        envelope: vec![1, 2, 3],
        ..unsent.clone()
    };
    let closed = pb::Report {
        id: 4,
        sealed: vec![9],
        closed_at: 8,
        closed_by: by.public().to_vec(),
        ..plain.clone()
    };
    let own = pb::Report {
        id: 5,
        ..mine.reported(&r, &me, "mine")
    };
    r.e.reports(vec![plain, unsent, unopened, closed, own]);
    let events = went(&mut r).1;
    let [Event::Reports(reports)] = events.as_slice() else {
        panic!("{events:?}");
    };
    let ids: Vec<u64> = reports.iter().map(|x| x.id).collect();
    assert_eq!(ids, [1, 2, 3, 4], "one's own message is left out");
    let shown = reports[0].reported.as_ref().unwrap();
    assert_eq!(shown.sender, author.identity.public());
    assert_eq!(shown.text, "buy now");
    assert_eq!(
        (reports[0].comment.as_str(), reports[0].created_at),
        ("look", 5)
    );
    assert_eq!(
        reports[1].problem.as_deref(),
        Some(
            "The server didn't send the reported message with this report (too many large ones are open), so who sent it can't be confirmed. Close older reports to see it."
        )
    );
    assert_eq!(
        reports[2].problem.as_deref(),
        Some("This device can't read the reported message, so who sent it can't be confirmed.")
    );
    assert!(reports[3].problem.is_some() && reports[3].reported.is_none());
    assert_eq!(reports[3].closed, Some((8, Some(by.public()))));
}

/// A text or change this device sent, taken as `id`.
fn note(r: &mut Read, id: u64, content: pb::Content, unread: bool) -> [u8; 16] {
    let text = Queued::new(content);
    let send_id = text.send_id;
    let (hub, space) = (r.e.hub_name().to_owned(), r.e.hub_space());
    let channel = r.channel;
    r.e.sent_mut().push_back(SentText {
        hub,
        space,
        since: 0,
        id,
        channel,
        text,
        taken_at: 0,
        earlier: Vec::new(),
        unread,
    });
    send_id
}

fn reaction(target: u64, of: u8, emoji: &str) -> pb::Content {
    let reaction = pb::Reaction {
        target,
        target_ref: vec![of; 16],
        emoji: emoji.into(),
        ..Default::default()
    };
    pb::Content {
        kind: Some(pb::content::Kind::Reaction(reaction)),
    }
}

/// What opening a message of `channel` sent by `r`'s own member gives.
fn opened(r: &Read, nonce: [u8; 16], content: pb::Content) -> Opened {
    Opened {
        channel: r.channel,
        identity: r.e.identity(),
        device: r.e.device().device_key(),
        epoch: 0,
        sent_at: r.e.now(),
        content,
        gossip: None,
        id: [0; 32],
        body_id: [0; 32],
        nonce: nonce.to_vec(),
        names_key: None,
        newest_names_key: None,
        profile: Vec::new(),
        sealed_profile: Vec::new(),
        token_key: None,
        tokens_ended: None,
        disappears_after: 0,
    }
}

/// What the hub has is compared first, and what is lost told; only then does
/// what is heard let go of what came before it.
#[test]
fn an_own_change_heard_while_one_waits_to_be_compared_tells_then_lets_go() {
    let mut r = Read::owned();
    note(&mut r, 50, reaction(3, 2, "+"), false);
    let nonce = note(&mut r, 100, reaction(4, 1, "+"), true);
    r.e.take_keep();
    went(&mut r);
    // The hub has another message's reaction under that try.
    let there = opened(&r, nonce, reaction(3, 2, "+"));
    let m = pb::StoredMessage {
        id: 100,
        channel: r.channel,
        ..Default::default()
    };
    r.e.own_change_heard(&m, &there);
    let (requests, events) = went(&mut r);
    assert!(
        matches!(events.as_slice(), [Event::ChangeLost { .. }]),
        "{events:?}"
    );
    assert!(r.e.sent_mut().is_empty(), "the earlier one is let go too");
    assert_eq!(requests, []);
    assert_eq!(r.e.take_keep(), Keep::State);
}

#[test]
fn an_edit_from_another_device_is_what_a_text_says_from_then_on() {
    let mut r = Read::owned();
    let text = pb::Content {
        kind: Some(pb::content::Kind::Text(pb::Text {
            body: "old".into(),
            ..Default::default()
        })),
    };
    let send_id = note(&mut r, 10, text, false);
    let of = moose_e2ee::encryption::message_ref(&r.e.identity(), &send_id);
    let edit = pb::Edit {
        target: 10,
        target_ref: of.to_vec(),
        body: "new".into(),
        ..Default::default()
    };
    let edit = pb::Content {
        kind: Some(pb::content::Kind::Edit(edit)),
    };
    let there = opened(&r, [7; 16], edit);
    r.e.take_keep();
    went(&mut r);
    let m = pb::StoredMessage {
        id: 20,
        channel: r.channel,
        ..Default::default()
    };
    r.e.own_change_heard(&m, &there);
    let sent = &r.e.sent_mut()[0];
    assert_eq!(
        (sent.text.edited_in, crate::said(&sent.text.content)),
        (20, "new")
    );
    assert_eq!(went(&mut r), (vec![], vec![]));
    assert_eq!(r.e.take_keep(), Keep::Soon);
}

#[test]
fn posts_are_asked_for_once_at_a_time_and_again_when_asked_meanwhile() {
    let mut r = Read::owned();
    let posts = Request::GetWebhookPosts(pb::GetWebhookPosts {});
    went(&mut r);
    r.e.ask_posts();
    r.e.ask_posts();
    assert_eq!(went(&mut r).0, std::slice::from_ref(&posts));
    let waiting = |p: &Pending| matches!(p, Pending::WebhookPosts);
    r.answer(waiting, Reply::WebhookPosts(Default::default()));
    assert_eq!(went(&mut r).0, std::slice::from_ref(&posts));
    r.answer(waiting, Reply::WebhookPosts(Default::default()));
    assert_eq!(went(&mut r).0, []);

    // Refused, it may be asked anew.
    r.e.ask_posts();
    went(&mut r);
    r.answer(waiting, Reply::Error(Default::default()));
    r.e.ask_posts();
    assert_eq!(went(&mut r).0, std::slice::from_ref(&posts));
    r.answer(waiting, Reply::WebhookPosts(Default::default()));

    // The clock was set back: what was passed on counts no more.
    let later = r.e.now_ms() + 3 * crate::POSTS_AT_ONCE * crate::POST_MS;
    r.e.set_posts_until(later);
    r.e.ask_posts();
    assert_eq!(went(&mut r).0, [posts]);
    assert_eq!(r.e.posts_at(), None);
}

#[test]
fn a_full_page_of_posts_has_the_next_asked_for_once_none_waits() {
    for full in [false, true] {
        let mut r = Read::owned();
        let by = r.owner_key();
        let hook = pb::CreateWebhook {
            channel: r.channel,
            name: "news".into(),
            token_hash: vec![1; 32],
            ..Default::default()
        };
        r.write(&by, Change::CreateWebhook(hook), None);
        let webhook = r.log().head_sequence;
        let (ch, posts) = (r.channel, Request::GetWebhookPosts(pb::GetWebhookPosts {}));
        *r.e.slots_mut().entry(ch).or_default().busy_mut() = true;
        went(&mut r);
        r.e.ask_posts();
        assert_eq!(went(&mut r).0, std::slice::from_ref(&posts));
        let count = crate::WEBHOOK_POSTS_PAGE - usize::from(!full);
        let page = (0..count as u64).map(|id| pb::WebhookPost {
            id: id + 1,
            webhook,
            channel: ch,
            content: "news".into(),
            received_at: 0,
        });
        let page = pb::WebhookPosts {
            posts: page.collect(),
        };
        let waiting = |p: &Pending| matches!(p, Pending::WebhookPosts);
        r.answer(waiting, Reply::WebhookPosts(page));
        assert_eq!(r.e.outbox().queue(ch).len(), count);
        r.e.relayed_one();
        assert!(!went(&mut r).0.contains(&posts), "some wait");
        r.e.outbox_mut().queue_mut(ch).clear();
        // Past the rate, so that it is the page alone that asks.
        r.e.set_posts_until(0);
        r.e.relayed_one();
        assert_eq!(went(&mut r).0.contains(&posts), full);
    }
}

#[test]
fn a_conversation_has_no_posts_to_ask_for() {
    let e = engine();
    let found = sign_entry(
        &e.keys().identity,
        0,
        None,
        T0 / 1000,
        Change::Found(pb::Found {
            name: "Chat".into(),
            owner_document: Some(e.keys().document.clone()),
            kind: pb::SpaceKind::Group.into(),
            ..Default::default()
        }),
    );
    let mut state = pb::ClientState::decode(e.snapshot().as_slice()).unwrap();
    state.log = vec![found];
    let mut e = Engine::restore(&state.encode_to_vec(), "chat.example").unwrap();
    e.tick(T0);
    e.set_signed_in(true);
    e.set_member(true);
    assert!(e.community().unwrap().is_conversation());
    e.take();
    e.ask_posts();
    e.pump();
    assert_eq!(e.take().0.len(), 0);
}

// -- Pages, deletions and pins -------------------------------------------

/// A channel whose group reads, and the envelope of a text this member
/// wrote in it.
fn read_with_a_text() -> (Read, Vec<u8>) {
    let mut r = Read::owned();
    let (channel, now) = (r.channel, r.e.now_ms());
    r.e.send_text(channel, "hello", now);
    let head = r.log().head_sequence;
    let (sent, _) = r.send_queued(head).expect("a message");
    r.e.outbox_mut().queue_mut(channel).clear();
    r.e.clear_queued_requests();
    r.e.clear_inflight_requests();
    r.e.take();
    (r, sent.envelope)
}

/// An event in short.
fn short(event: &Event) -> String {
    match event {
        Event::Message(m) => format!("message {}", m.id),
        Event::DeletedRoot { id, .. } => format!("deleted root {id}"),
        Event::HistoryRead { newest, .. } => format!("history to {newest:?}"),
        Event::ThreadRead {
            before,
            next,
            ids,
            had,
            ..
        } => format!("thread before {before} next {next:?} {ids:?} had {had:?}"),
        Event::PostsRead { before, next, .. } => format!("posts before {before} next {next:?}"),
        Event::HeadlinesRead { roots, whole, .. } => {
            format!("headlines of {} roots, whole {whole}", roots.len())
        }
        Event::Pins { pins, id, .. } => format!("{} pins of {id}", pins.len()),
        Event::ChannelReady { .. } => "ready".into(),
        other => format!("{other:?}"),
    }
}

/// A request for history in short: every field that is set.
fn asked(request: &Request) -> String {
    let Request::GetHistory(g) = request else {
        return format!("{request:?}");
    };
    let mut said = String::new();
    let numbers = [
        ("thread", g.thread),
        ("before", g.before),
        ("after", g.after),
        ("limit", u64::from(g.limit)),
    ];
    for (name, n) in numbers.into_iter().filter(|(_, n)| *n > 0) {
        said += &format!("{name} {n} ");
    }
    let flags = [
        ("deletions", g.deletions),
        ("roots", g.deleted_roots),
        ("pins", g.pins),
        ("activity", g.by_activity),
        (
            "without-control",
            g.control == i32::from(pb::ControlRows::Without),
        ),
        (
            "only-control",
            g.control == i32::from(pb::ControlRows::Only),
        ),
    ];
    for (name, _) in flags.into_iter().filter(|(_, set)| *set) {
        said += &format!("{name} ");
    }
    if !g.ids.is_empty() {
        said += &format!("ids {:?} ", g.ids);
    }
    if !g.headlines_of.is_empty() {
        said += &format!("headlines of {:?} ", g.headlines_of);
    }
    said.trim_end().into()
}

fn gone(r: &mut Read) -> (Vec<String>, Vec<String>) {
    let (requests, events) = went(r);
    (
        requests.iter().map(asked).collect(),
        events.iter().map(short).collect(),
    )
}

fn row(channel: Id, id: u64) -> pb::StoredMessage {
    pb::StoredMessage {
        id,
        channel,
        ..Default::default()
    }
}

fn root(channel: Id, id: u64) -> pb::StoredMessage {
    pb::StoredMessage {
        deleted_hash: vec![1; 32],
        ..row(channel, id)
    }
}

/// Answers the request in flight that `to` picks with `messages`.
fn page(
    r: &mut Read,
    to: impl Fn(&Pending) -> bool,
    messages: Vec<pb::StoredMessage>,
) -> (Vec<String>, Vec<String>) {
    r.answer(
        to,
        Reply::Messages(pb::Messages {
            messages,
            ..Default::default()
        }),
    );
    gone(r)
}

fn thread_of(root: u64, before: u64) -> impl Fn(&Pending) -> bool {
    move |p| matches!(p, Pending::Thread { root: r, before: b, .. } if (*r, *b) == (root, before))
}

#[test]
fn paging_back_and_forth_asks_for_the_deletions_of_what_is_older_only() {
    let (mut r, _) = read_with_a_text();
    let ch = r.channel;
    let older = |after: u64| format!("after {after} limit 100 deletions");
    let thread = |root: u64| format!("thread {root} limit 100 roots");
    let none = Vec::<String>::new();
    r.e.load_thread(ch, 9_000, 0);
    assert_eq!(
        gone(&mut r),
        (vec![older(8_000), thread(9_000)], none.clone())
    );
    r.e.load_thread(ch, 5_000, 0);
    assert_eq!(
        gone(&mut r),
        (vec![older(5_000), thread(5_000)], none.clone())
    );

    let deletion = |id| pb::StoredMessage {
        deletion: true,
        ..row(ch, id)
    };
    // Both were opened before.
    let seen = &mut r.e.channels_mut().entry(ch).or_default().seen;
    seen.extend([9_500, 9_600]);
    let heard = |r: &Read| {
        let ch = &r.e.channels()[&r.channel];
        (
            ch.heard_deletions,
            ch.deletions_from,
            ch.deletions_caught_up,
        )
    };
    let from_older = |p: &Pending| {
        matches!(
            p,
            Pending::Deletions {
                from: Some(5_000),
                ..
            }
        )
    };
    let nothing = (none.clone(), none.clone());
    assert_eq!(page(&mut r, from_older, vec![deletion(9_500)]), nothing);
    assert_eq!(heard(&r), (Some(9_000), 5_000, false));
    r.e.load_thread(ch, 7_000, 0);
    assert_eq!(gone(&mut r), (vec![thread(7_000)], none.clone()));
    r.e.load_thread(ch, 4_000, 0);
    assert_eq!(
        gone(&mut r),
        (vec![older(4_000), thread(4_000)], none.clone())
    );
    let all = |p: &Pending| matches!(p, Pending::Deletions { from: None, .. });
    assert_eq!(page(&mut r, all, vec![deletion(9_600)]), nothing);
    assert_eq!(heard(&r), (Some(9_600), 5_000, true));
}

#[test]
fn a_thread_page_tells_what_was_had_before_it_was_read() {
    let (mut r, envelope) = read_with_a_text();
    let ch = r.channel;
    let text = pb::StoredMessage {
        envelope,
        ..row(ch, 5)
    };
    let rows = vec![text, root(ch, 7)];
    r.e.load_thread(ch, 3, 0);
    gone(&mut r);
    let said = |had: &str| {
        vec![
            "deleted root 7".to_owned(),
            "history to Some(7)".to_owned(),
            format!("thread before 0 next Some(0) [5, 7] had [{had}]"),
        ]
    };
    let mut first = said("");
    first.insert(1, "message 5".into());
    assert_eq!(page(&mut r, thread_of(3, 0), rows.clone()).1, first);
    r.e.load_thread(ch, 3, 0);
    gone(&mut r);
    assert_eq!(page(&mut r, thread_of(3, 0), rows).1, said("5"));

    // A full page goes on; the same one again does not.
    let full: Vec<_> = (101..=200).map(|id| root(ch, id)).collect();
    for (before, next) in [(0, 101), (101, 0)] {
        r.e.load_thread(ch, 3, before);
        gone(&mut r);
        let (_, events) = page(&mut r, thread_of(3, before), full.clone());
        let last = events.last().unwrap();
        assert!(
            last.starts_with(&format!("thread before {before} next Some({next}) [101,")),
            "{last}"
        );
    }
}

#[test]
fn a_page_of_posts_is_told_before_the_deletions_of_what_is_older_are_asked() {
    let (mut r, _) = read_with_a_text();
    let ch = r.channel;
    r.e.load_thread(ch, 9_000, 0);
    gone(&mut r);
    let posts = |p: &Pending| matches!(p, Pending::Posts { .. });
    for (before, given, next) in [(0, 40, 40), (40, 40, 0)] {
        r.e.load_posts(ch, before, false);
        let mut request = "limit 50 roots activity".to_owned();
        if before > 0 {
            request = format!("before {before} {request}");
        }
        assert_eq!(gone(&mut r).0, [request]);
        r.answer(
            posts,
            Reply::Messages(pb::Messages {
                messages: vec![root(ch, 50)],
                next: given,
                ..Default::default()
            }),
        );
        let (requests, events) = gone(&mut r);
        assert_eq!(requests, ["after 50 limit 100 deletions"]);
        let told = format!("posts before {before} next Some({next})");
        assert_eq!(events, ["deleted root 50".to_owned(), told]);
    }
}

#[test]
fn pin_lists_are_read_further_back_until_one_counts_or_none_can() {
    let (mut r, _) = read_with_a_text();
    let ch = r.channel;
    let lists = |p: &Pending| matches!(p, Pending::PinLists { .. });
    let none = Vec::<String>::new();
    r.e.channels_mut()
        .entry(ch)
        .or_default()
        .seen
        .extend(21..=40);
    let full: Vec<_> = (21..=40).map(|id| row(ch, id)).collect();

    // One that doesn't open yet says nothing.
    r.e.ask_pins(ch, 0, 1);
    assert_eq!(gone(&mut r).0, ["limit 20 pins"]);
    let unopened = pb::StoredMessage {
        envelope: vec![1, 2, 3],
        pins: true,
        ..row(ch, 50)
    };
    let read = page(&mut r, lists, vec![unopened]);
    assert_eq!(read, (none.clone(), vec!["history to Some(50)".into()]));
    assert!(r.e.channels()[&ch].pins.is_none());

    r.e.ask_pins(ch, 0, 1);
    gone(&mut r);
    let read = page(&mut r, lists, full.clone());
    let further = vec!["before 21 limit 20 pins".to_owned()];
    assert_eq!(read, (further, vec!["history to Some(40)".into()]));

    // The last page there is: nothing is pinned, and that is said once.
    let last = |p: &Pending| matches!(p, Pending::PinLists { page: 5, .. });
    let once: &[&str] = &["history to Some(40)", "0 pins of 0"];
    for told in [once, &once[..1]] {
        r.e.ask_pins(ch, 0, 5);
        gone(&mut r);
        let (requests, events) = page(&mut r, last, full.clone());
        assert_eq!(requests, none);
        assert_eq!(events, told);
    }
}

#[test]
fn a_channel_that_gets_ready_asks_newest_pins_deletions_and_late_in_this_order() {
    let (mut r, _) = read_with_a_text();
    let ch = r.channel;
    let kept = r.e.channels_mut().entry(ch).or_default();
    (kept.heard_deletions, kept.deletions_from) = (Some(9_000), 8_000);
    kept.late.insert(3_000);
    *r.e.slots_mut().get_mut(&ch).unwrap().busy_mut() = false;
    r.e.in_step(ch).unwrap();
    let (requests, events) = gone(&mut r);
    assert_eq!(
        requests,
        [
            "limit 50 roots without-control",
            "limit 20 pins",
            "after 8000 limit 100 deletions",
            "after 3000 limit 100 deletions",
            "roots ids [3000]",
        ]
    );
    assert_eq!(events, ["ready"]);

    // One on its way is not asked for again.
    r.e.channels_mut().entry(ch).or_default().late.insert(3_000);
    r.e.ask_late(ch);
    assert_eq!(gone(&mut r), (vec![], vec![]));
}

#[test]
fn a_page_of_rows_that_show_nothing_asks_for_those_left_out_then_reads_on() {
    let (mut r, _) = read_with_a_text();
    let ch = r.channel;
    r.e.channels_mut()
        .entry(ch)
        .or_default()
        .seen
        .extend(101..=150);
    r.e.ask_newest(ch);
    gone(&mut r);
    let back = |p: &Pending| matches!(p, Pending::History { back: Some(_), .. });
    let rows = (101..=150).map(|id| pb::StoredMessage {
        control: true,
        ..row(ch, id)
    });
    r.answer(
        back,
        Reply::Messages(pb::Messages {
            messages: rows.collect(),
            control_apart: true,
            ..Default::default()
        }),
    );
    let (requests, events) = gone(&mut r);
    assert_eq!(
        requests,
        [
            "limit 100 only-control",
            "before 101 limit 100 roots without-control",
        ]
    );
    assert_eq!(events, Vec::<String>::new());
    let (requests, events) = page(&mut r, back, Vec::new());
    assert_eq!(
        (requests, events),
        (vec![], vec!["history to Some(150)".to_owned()])
    );
    assert!(r.e.channels()[&ch].newest_read);
}

#[test]
fn a_message_stored_again_under_another_id_is_shown_once() {
    let (mut r, envelope) = read_with_a_text();
    let ch = r.channel;
    let text = |id| pb::StoredMessage {
        envelope: envelope.clone(),
        ..row(ch, id)
    };
    let loaded = |p: &Pending| matches!(p, Pending::History { back: None, .. });
    r.e.load_messages(ch, vec![5, 6]);
    gone(&mut r);
    let (_, events) = page(&mut r, loaded, vec![text(5), text(6)]);
    assert_eq!(events, ["message 5", "history to Some(6)"]);

    // Nor as it arrives; and the first is not shown a second time.
    r.e.arrives(text(8));
    assert_eq!(gone(&mut r).1, Vec::<String>::new());
    r.e.load_messages(ch, vec![5]);
    gone(&mut r);
    assert_eq!(
        page(&mut r, loaded, vec![text(5)]).1,
        ["history to Some(5)"]
    );
    // Unless the app lost it.
    r.e.load_again(ch, vec![5]);
    gone(&mut r);
    let (_, events) = page(&mut r, loaded, vec![text(5)]);
    assert_eq!(events, ["message 5", "history to Some(5)"]);
}

#[test]
fn headlines_are_read_fifty_roots_and_ten_pages_at_most() {
    let (mut r, _) = read_with_a_text();
    let ch = r.channel;
    let none = Vec::<String>::new();
    r.e.load_headlines(ch, (9_000..9_051).collect());
    let first: Vec<u64> = (9_000..9_050).collect();
    let (asked, told) = gone(&mut r);
    let of = |roots: &[u64]| format!("limit 100 headlines of {roots:?}");
    assert_eq!(
        (&asked[1..], told),
        (&[of(&first), of(&[9_050])][..], none.clone())
    );
    // Deleted by a deletion read since, so nothing opens.
    let full = |newest: u64| {
        let rows = (0..100).map(|n| root(ch, newest - n));
        rows.collect::<Vec<_>>()
    };
    let of_one = |at: u8| move |p: &Pending| matches!(p, Pending::Headlines { roots, page, .. } if roots.len() == 1 && *page == at);
    let mut newest = 100_000;
    for at in 1..10 {
        let (asked, told) = page(&mut r, of_one(at), full(newest));
        let before = newest - 99;
        assert_eq!(
            asked,
            [format!("before {before} limit 100 headlines of [9050]")]
        );
        assert!(
            told.iter().all(|t| t.starts_with("deleted root")),
            "{told:?}"
        );
        newest -= 100;
    }
    let (asked, told) = page(&mut r, of_one(10), full(newest));
    assert_eq!(asked, none);
    assert_eq!(told.last().unwrap(), "headlines of 1 roots, whole false");

    // A short page is all there is.
    let (_, told) = page(
        &mut r,
        |p| matches!(p, Pending::Headlines { roots, .. } if roots.len() == 50),
        Vec::new(),
    );
    assert_eq!(told, ["headlines of 50 roots, whole true"]);

    r.e.load_headlines(ch, Vec::new());
    let (asked, told) = gone(&mut r);
    assert_eq!(
        (asked, told),
        (none, vec!["headlines of 0 roots, whole true".to_owned()])
    );
}

#[test]
fn posts_by_when_they_were_sent_go_on_before_the_oldest_until_a_page_is_empty() {
    let (mut r, _) = read_with_a_text();
    let ch = r.channel;
    gone(&mut r);
    let posts = |p: &Pending| matches!(p, Pending::Posts { .. });
    for (before, ids, next) in [(0, vec![50, 40], 40), (40, vec![], 0)] {
        r.e.load_posts(ch, before, true);
        assert!(!gone(&mut r).0[0].ends_with("activity"));
        r.answer(
            posts,
            Reply::Messages(pb::Messages {
                messages: ids.into_iter().map(|id| root(ch, id)).collect(),
                ..Default::default()
            }),
        );
        let told = r.e.take().1;
        assert!(told.iter().any(|e| matches!(e,
            Event::PostsRead { newest: true, next: Some(n), .. } if *n == next)));
    }
}
