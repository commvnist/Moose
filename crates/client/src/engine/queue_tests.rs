//! What becomes of what is queued to be sent: what the app is told to keep of
//! it, what is taken out, and in what order it is given back.

use moose_proto::Message as _;

use crate::engine::tests::{T0, engine};
use crate::names::names_keys::Read;
use crate::*;

/// A send of `channel` that the server has or is about to.
fn with_the_server(e: &mut Engine, channel: Id) {
    e.request(
        Pending::Send {
            channel,
            slot: channel,
            send_id: Vec::new(),
            hash: [0; 32],
            paid: Vec::new(),
            repeat: false,
            emptied: false,
            names_key: None,
        },
        Request::GetHead(pb::GetHead::default()),
    );
}

fn text(body: &str) -> Outgoing {
    Outgoing::Text(Queued::text(body))
}

fn nothing() -> Outgoing {
    Outgoing::Control(pb::Content::default())
}

fn pins() -> Outgoing {
    Outgoing::Pins(pb::Content::default())
}

fn edit(target: u64, body: &str) -> pb::Content {
    pb::Content {
        kind: Some(pb::content::Kind::Edit(pb::Edit {
            target,
            target_ref: vec![target as u8; 16],
            body: body.into(),
            ..Default::default()
        })),
    }
}

/// What waits in `channel`, item by item.
fn waiting(e: &Engine, channel: Id) -> Vec<String> {
    let queued = e.outbox.queue(channel).iter();
    queued
        .map(|o| match o {
            Outgoing::Text(t) if !t.deletes.is_empty() => "deletion".into(),
            Outgoing::Text(t) if t.said().is_empty() => t.body().into(),
            Outgoing::Text(t) => t.said().into(),
            Outgoing::Control(_) => "control".into(),
            Outgoing::Pins(_) => "pins".into(),
            Outgoing::NamesKey => "names key".into(),
        })
        .collect()
}

/// The texts given back since the last look, with their channels.
fn given_back(e: &mut Engine) -> Vec<(Id, String)> {
    let events = e.take().1.into_iter();
    events
        .filter_map(|event| match event {
            Event::Failed {
                channel: Some(channel),
                unsent: Some(unsent),
                ..
            } => Some((channel, unsent.text.body)),
            _ => None,
        })
        .collect()
}

/// What [`Engine::take_queued`] gave: each entry's send id, and whether it
/// says the text is done with.
fn taken(e: &mut Engine) -> Vec<([u8; 16], bool)> {
    let entries = e.take_queued().into_iter();
    entries
        .map(|bytes| {
            let since = pb::QueuedSince::decode(bytes.as_slice()).unwrap();
            let send_id = since.text.unwrap().send_id;
            (send_id.try_into().unwrap(), since.done)
        })
        .collect()
}

fn since(channel: Id, text: &Queued, done: bool) -> Vec<u8> {
    pb::QueuedSince {
        channel,
        text: Some(text.saved()),
        done,
    }
    .encode_to_vec()
}

fn last_send_id(e: &Engine, channel: Id) -> [u8; 16] {
    let Some(Outgoing::Text(text)) = e.outbox.queue(channel).back() else {
        panic!("no text");
    };
    text.send_id
}

fn send_ids(e: &Engine) -> Vec<[u8; 16]> {
    e.queued().into_iter().map(|u| u.send_id).collect()
}

#[test]
fn what_the_app_is_to_keep_of_the_queue_comes_in_order() {
    let mut r = Read::owned();
    let (channel, now) = (r.channel, r.e.now_ms());
    r.e.take_queued();
    r.e.send_text(channel, "one", now);
    r.e.send_text(channel, "two", now);
    let [one, two] = send_ids(&r.e)[..] else {
        panic!("two wait");
    };
    assert_eq!(taken(&mut r.e), [(one, false), (two, false)]);
    assert_eq!(taken(&mut r.e), []);

    // What changes of a text before the app takes it stays in its place.
    r.e.send_text(channel, "three", now);
    r.e.send_content(channel, edit(4, "edited"), None, now);
    let [_, _, three] = send_ids(&r.e)[..] else {
        panic!("three texts wait");
    };
    // An edit is no text that `queued` lists.
    let edited = last_send_id(&r.e, channel);
    let sequence = r.log().head_sequence;
    r.send_queued(sequence).expect("the first goes");
    assert_eq!(
        taken(&mut r.e),
        [(three, false), (edited, false), (one, false)]
    );

    // Sent; then an edit dropped by the deletion of its message, which keeps
    // it, and what is given up.
    r.accept(9, now / 1_000);
    r.e.delete_message(channel, &[(4, [4; 16])], None, Signing::Never, now);
    let deletion = last_send_id(&r.e, channel);
    let kept = taken(&mut r.e);
    assert_eq!(kept.first(), Some(&(one, true)));
    assert!(kept.contains(&(edited, true)));
    let at = |id| kept.iter().position(|&k| k == id).unwrap();
    assert!(at((edited, true)) < at((deletion, false)));
    r.e.clear_queued_requests();
    r.e.clear_inflight_requests();
    r.e.stop_sending();
    assert_eq!(
        taken(&mut r.e),
        [(two, true), (three, true), (deletion, true)]
    );
}

#[test]
fn a_queued_text_given_again_takes_its_place_unless_it_was_sent_or_done_with() {
    let mut e = engine();
    e.outbox.queue_mut(1).extend([text("one"), text("two")]);
    let [one, two] = send_ids(&e)[..] else {
        panic!("two wait");
    };
    let held = |send_id: [u8; 16], body: &str| {
        let mut text = Queued::text(body);
        text.send_id = send_id;
        text
    };

    // There: queue_again puts what it holds in its place, take_over leaves it.
    assert!(
        e.take_over(&since(1, &held(one, "taken"), false), T0)
            .unwrap()
    );
    assert_eq!(waiting(&e, 1), ["one", "two"]);
    // Also in another channel than the one named.
    assert!(
        e.take_over(&since(2, &held(one, "taken"), false), T0)
            .unwrap()
    );
    assert_eq!(waiting(&e, 2), Vec::<String>::new());
    assert_eq!(taken(&mut e), []);
    e.queue_again(&since(1, &held(one, "again"), false))
        .unwrap();
    assert_eq!(waiting(&e, 1), ["again", "two"]);

    // Done with: queue_again drops it, take_over changes nothing.
    assert!(!e.take_over(&since(1, &held(two, ""), true), T0).unwrap());
    assert_eq!(waiting(&e, 1), ["again", "two"]);
    e.queue_again(&since(1, &held(two, ""), true)).unwrap();
    assert_eq!(waiting(&e, 1), ["again"]);

    // Sent: neither queues it.
    let sent = Queued::text("sent");
    e.sent_mut().push_back(SentText {
        hub: "chat.example".into(),
        space: 0,
        since: 0,
        id: 9,
        channel: 1,
        text: sent.clone(),
        taken_at: 0,
        earlier: Vec::new(),
        unread: false,
    });
    assert!(!e.take_over(&since(1, &sent, false), T0).unwrap());
    e.queue_again(&since(1, &sent, false)).unwrap();
    assert_eq!(waiting(&e, 1), ["again"]);

    // Neither: it goes last.
    e.queue_again(&since(1, &Queued::text("new"), false))
        .unwrap();
    assert_eq!(waiting(&e, 1), ["again", "new"]);
    assert_eq!(taken(&mut e), []);
}

#[test]
fn dropping_from_the_queue_spares_the_item_with_the_server_and_no_other() {
    for sending in [true, false] {
        let mut e = engine();
        let queue = [text("a"), text("b"), nothing(), text("c")];
        e.outbox.queue_mut(1).extend(queue);
        let ids = send_ids(&e);
        if sending {
            with_the_server(&mut e, 1);
        }
        with_the_server(&mut e, 2);
        e.drop_queued(1, |_| true);
        let from = usize::from(sending);
        let left: &[&str] = if sending {
            &["a", "control"]
        } else {
            &["control"]
        };
        assert_eq!(waiting(&e, 1), left, "{sending}");
        let done: Vec<_> = ids[from..].iter().map(|&id| (id, true)).collect();
        assert_eq!(taken(&mut e), done, "{sending}");
    }
}

#[test]
fn a_closed_channel_keeps_of_its_queue_the_item_with_the_server_alone() {
    for sending in [true, false] {
        let mut e = engine();
        let queue = [text("a"), nothing(), text("b")];
        e.outbox.queue_mut(1).extend(queue);
        if sending {
            with_the_server(&mut e, 1);
        }
        with_the_server(&mut e, 2);
        e.give_up_unreadable();
        let (left, back): (&[&str], &[&str]) = if sending {
            (&["a"], &["b"])
        } else {
            (&[], &["a", "b"])
        };
        assert_eq!(waiting(&e, 1), left, "{sending}");
        let back: Vec<_> = back.iter().map(|&b| (1, b.to_owned())).collect();
        assert_eq!(given_back(&mut e), back, "{sending}");
    }
}

#[test]
fn queued_texts_are_given_back_channel_by_channel_in_the_order_written() {
    type GiveBack = fn(&mut Engine);
    let ways: [(GiveBack, bool); 3] = [
        (Engine::stop_sending, false),
        (Engine::give_up_unreadable, false),
        // Whoever was removed gets back the one with the server too.
        (Engine::no_longer_member, true),
    ];
    for (give_back, all) in ways {
        let mut e = engine();
        for channel in [3, 1, 2] {
            let queue = [text("first"), pins(), text("second")];
            e.outbox.queue_mut(channel).extend(queue);
        }
        with_the_server(&mut e, 2);
        give_back(&mut e);
        let texts = [
            (1, "first"),
            (1, "second"),
            (2, "first"),
            (2, "second"),
            (3, "first"),
            (3, "second"),
        ];
        let back = texts.iter().filter(|&&t| all || t != (2, "first"));
        let back: Vec<_> = back.map(|&(c, b)| (c, b.to_owned())).collect();
        assert_eq!(given_back(&mut e), back);
    }
}

#[test]
fn a_connection_that_ends_leaves_texts_and_pin_changes_queued() {
    let mut e = engine();
    let queue = [nothing(), text("a"), Outgoing::NamesKey, pins(), text("b")];
    e.outbox.queue_mut(1).extend(queue);
    e.outbox.queue_mut(2).extend([nothing()]);
    with_the_server(&mut e, 1);
    e.disconnected();
    assert_eq!(waiting(&e, 1), ["a", "pins", "b"]);
    assert_eq!(waiting(&e, 2), Vec::<String>::new());
}

#[test]
fn a_deletion_drops_from_the_queue_the_edits_never_tried() {
    let mut r = Read::owned();
    let (channel, now) = (r.channel, r.e.now_ms());
    r.e.send_as(channel, edit(4, "older"), None, [1; 16], now);
    r.e.send_again(channel, edit(4, "tried"), None, [2; 16], now);
    r.e.send_content(channel, edit(4, "newest"), None, now);
    r.e.send_content(channel, edit(5, "another's"), None, now);
    r.e.delete_message(channel, &[(4, [4; 16])], None, Signing::Never, now);
    assert_eq!(waiting(&r.e, channel), ["tried", "another's", "deletion"]);
    let Some(Outgoing::Text(deletion)) = r.e.outbox.queue(channel).back() else {
        panic!("no deletion");
    };
    let kept = deletion.edit.as_deref().map(|e| e.body.as_str());
    assert_eq!(kept, Some("newest"));
    assert_eq!(r.e.deletions_queued(), [(channel, 4)]);
    let edits = r.e.edits_queued();
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].edit.body, "another's");
}
