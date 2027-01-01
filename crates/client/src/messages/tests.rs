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
    r.e.slots_mut().entry(ch).or_default().busy = true;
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
            slot.previous = slot.group.take();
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
        r.e.slots_mut().entry(ch).or_default().busy = true;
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
