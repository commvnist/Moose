//! Seeds of the target `engine_lies`: a server that hides changes or answers
//! at the edge of what numbers hold, and members who break the rules.

use moose_proto::Message;
use moose_proto::v1::community_entry::Change;
use moose_proto::v1::content::Kind;
use moose_proto::v1::member_status::State;
use moose_proto::v1::response::Result as Answer;
use moose_proto::v1::{self as pb, AccountStep, Signed, set_overwrite};

use super::engine::{change, error, message, steps, text, with};
use super::messages::holding;
use super::{Seeds, input};
use crate::engine::{
    ACT, AGAIN, AUTOMATIC, CHANGE, CHOSEN, CONTROL, HIDDEN, JOINING, KEPT, KINDS, LATER, LIVE,
    MEMBER, OTHER, REPORT, SETTLE, STATUS, STEPS, WITH, WRITE,
};
use crate::log::{SHOWN_CODE, bot_card, ids, join};
use crate::people::{BOT, people, unsigned};

type Record = (u8, Vec<u8>);

/// A change the first member's app knows of and the server hides, which it
/// answers as `REFUSALS[refusal]` says once it is given it.
fn hidden(refusal: u8, change: Change) -> Record {
    hidden_by(refusal, 0, 0, change)
}

fn hidden_by(refusal: u8, author: usize, created_at: u64, change: Change) -> Record {
    let entry = pb::CommunityEntry {
        author: people()[author].id(),
        created_at,
        change: Some(change),
        ..Default::default()
    };
    (OTHER + (3 + 2 * refusal) * KINDS, entry.encode_to_vec())
}

/// `change`, made by `who`.
fn by(who: u8, all: Change) -> Record {
    (CHANGE + who * KINDS, change(all).1)
}

fn renamed(name: &str) -> Change {
    Change::SetCommunity(pb::SetCommunity {
        name: Some(name.into()),
        ..Default::default()
    })
}

/// Whether everybody sees the hidden channel.
fn seen(allow: bool) -> Change {
    seen_by(set_overwrite::Subject::Role(0), allow)
}

fn seen_by(who: set_overwrite::Subject, allow: bool) -> Change {
    const VIEW: u64 = moose_log::permissions::Permissions::VIEW_CHANNEL.0;
    Change::SetOverwrite(pb::SetOverwrite {
        target: Some(set_overwrite::Target::Channel(ids().hidden)),
        subject: Some(who),
        allow: if allow { VIEW } else { 0 },
        deny: if allow { 0 } else { VIEW },
    })
}

/// The answer to a request for statuses, `kept` there but empty.
fn none_kept() -> Record {
    let (_, mut bytes) = with(Answer::Statuses(pb::Statuses {
        kept: vec![0],
        ..Default::default()
    }));
    // The byte goes, and with it one from each length around it.
    let (at, kept) = (bytes.len(), [2 << 3 | 2, 1, 0]);
    assert!(bytes.ends_with(&kept));
    bytes.pop();
    bytes[at - 2] -= 1;
    bytes[at - 4] -= 1;
    (WITH, bytes)
}

pub fn lies() -> Seeds {
    let later = |n: u8| (LATER + n * KINDS, vec![]);
    let settle = || (SETTLE, vec![]);
    let again = || (AGAIN, vec![]);
    let act = |choice: u8, bytes: &[u8]| (ACT + choice * KINDS, bytes.to_vec());
    let control = |who: u8, kind: Kind| message(who, CONTROL, kind);
    // The first member brings the entries that many places after the
    // server's newest.
    let brings = |places: &[u8]| {
        let entry = |&n: &u8| Signed {
            body: vec![n],
            signature: vec![],
            second: Vec::new(),
        };
        let entries = places.iter().map(entry).collect();
        control(0, Kind::EntriesDelivery(pb::EntriesDelivery { entries }))
    };
    let hi = || message(0, LIVE, text("hi"));
    // Their message names what the server hid, and they bring it.
    let told = |start: u8, hidden: &[Record], then: &[Record]| {
        let heard = [hi(), settle(), brings(&[0, 1]), settle()];
        input(&[start], &[&[settle()], hidden, &heard, then].concat())
    };
    let kicked = |who: usize| {
        Change::Kick(pb::Kick {
            member: people()[who].id(),
            ..Default::default()
        })
    };
    let wants_entries = |after: u64, through: u64| {
        let wanted = pb::EntriesRequest {
            after,
            through,
            device: people()[1].device.public().to_vec(),
        };
        control(0, Kind::EntriesRequest(wanted))
    };
    let wants_keys = |n: u8, not_from: Vec<Vec<u8>>| {
        let wanted = pb::KeyringRequest {
            seal_key: vec![n; 32],
            not_from,
            ..Default::default()
        };
        control(0, Kind::KeyringRequest(wanted))
    };
    let brings_keys = Kind::KeyringDelivery(pb::KeyringDelivery {
        device_key: people()[0].device.public().to_vec(),
        request_seal_key: vec![13; 32],
        ..Default::default()
    });
    let spam = pb::ReportBody {
        sealed_message: holding(text("spam")),
        reason: pb::ReportReason::Spam as i32,
        ..Default::default()
    };
    let busy = pb::MemberStatus {
        changed_at: 200_000_000,
        state: State::DoNotDisturb as i32,
        text: "At lunch".into(),
        own_text: true,
        ..Default::default()
    };
    let away = pb::MemberStatus {
        raised: 60_000_000,
        state: State::Away as i32,
        ..busy.clone()
    };
    let unfit = pb::MemberStatus {
        text: "a\u{1}".into(),
        ..Default::default()
    };
    let said = |who: u8, how: u8, status: &pb::MemberStatus| {
        (STATUS + (who + 4 * how) * KINDS, status.encode_to_vec())
    };
    let moderators = Change::SetMemberRoles(pb::SetMemberRoles {
        member: people()[2].id(),
        roles: vec![ids().managers, ids().helpers],
    });
    let let_in = set_overwrite::Subject::Member(people()[3].id());
    // Whether it takes bots is for the server alone.
    let bot = Change::EditBot(pb::EditBot {
        bot: people()[BOT].id(),
        card: Some(bot_card(vec![])),
        grants: vec![],
    });
    // The server lists an account's steps one way, the log another.
    let called = |who: usize, name: &str| AccountStep {
        display_name: name.into(),
        ..people()[who].next_step(&people()[who].device)
    };
    let logged = |who: usize, name: &str| {
        let mut named = [unsigned(&called(who, name))];
        crate::people::steps(&mut named, Some(people()[who].chain()));
        Change::Account(pb::Account {
            account: people()[who].id(),
            steps: [people()[who].steps(), named.to_vec()].concat(),
        })
    };
    let retried = [later(3), settle(), later(3), settle(), later(3), settle()];
    vec![
        (
            "given back",
            input(
                &[MEMBER],
                &[
                    settle(),
                    hidden(0, renamed("Else")),
                    hidden(0, renamed("More")),
                    hi(),
                    hi(),
                    hidden(0, renamed("Most")),
                    hi(),
                    hi(),
                    settle(),
                    brings(&[0]),
                    settle(),
                    brings(&[1]),
                    settle(),
                    brings(&[0]),
                    settle(),
                    (WRITE, b"hello".to_vec()),
                    settle(),
                ],
            ),
        ),
        (
            "refused",
            told(
                MEMBER,
                &[hidden(1, kicked(2))],
                &[(WRITE, b"held".to_vec()), settle()],
            ),
        ),
        (
            "another instead",
            input(
                &[MEMBER],
                &[
                    settle(),
                    hidden(1, renamed("Else")),
                    hidden(1, renamed("More")),
                    hi(),
                    settle(),
                    brings(&[0, 1]),
                    (WITH, vec![]),
                    by(1, renamed("Other")),
                    settle(),
                ],
            ),
        ),
        (
            "out of place",
            told(MEMBER, &[hidden(2, renamed("Else"))], &retried),
        ),
        (
            "failing",
            told(MEMBER, &[hidden(3, renamed("Else"))], &retried),
        ),
        (
            "failing at all",
            told(MEMBER, &[hidden(4, renamed("Else"))], &retried),
        ),
        (
            "may be refused",
            told(MEMBER, &[hidden(1, bot)], &retried[..2]),
        ),
        (
            "too far ahead",
            told(
                MEMBER,
                &[hidden_by(0, 0, u64::MAX, renamed("Else"))],
                &retried[..2],
            ),
        ),
        (
            "without an answer",
            input(
                &[MEMBER],
                &[
                    settle(),
                    hidden(0, renamed("Else")),
                    hi(),
                    with(Answer::Entries(pb::Entries::default())),
                    later(3),
                    settle(),
                ],
            ),
        ),
        (
            "two of one place",
            input(
                &[MEMBER],
                &[
                    settle(),
                    hidden(0, renamed("Else")),
                    by(0, renamed("Other")),
                    hi(),
                    settle(),
                ],
            ),
        ),
        (
            "opened",
            input(
                &[MEMBER],
                &[
                    settle(),
                    by(0, moderators),
                    by(2, seen(true)),
                    settle(),
                    act(3, b"anyway"),
                    settle(),
                    by(0, seen(false)),
                    // Who it lets in goes, and comes back.
                    by(3, join(3, SHOWN_CODE)),
                    by(2, seen_by(let_in, true)),
                    by(0, renamed("Else")),
                    by(0, kicked(3)),
                    by(0, renamed("More")),
                    by(3, join(3, SHOWN_CODE)),
                    by(2, seen(true)),
                    settle(),
                ],
            ),
        ),
        (
            "unnamed",
            input(
                &[MEMBER],
                &[
                    settle(),
                    later(13),
                    message(0, LIVE, text("spam")),
                    (REPORT, spam.encode_to_vec()),
                    settle(),
                    later(3),
                    settle(),
                ],
            ),
        ),
        (
            "keys wanted",
            input(
                &[MEMBER],
                &[&[
                    settle(),
                    wants_keys(1, vec![]),
                    error(pb::ErrorCode::AlreadyDone),
                    wants_keys(2, vec![people()[2].id()]),
                    error(pb::ErrorCode::AlreadyDone),
                    settle(),
                ][..]]
                .into_iter()
                .chain([&(3..14).map(|n| wants_keys(n, vec![])).collect::<Vec<_>>()[..]])
                .chain([&[
                    settle(),
                    control(2, brings_keys),
                    settle(),
                    later(4),
                    later(4),
                    settle(),
                ][..]])
                .collect::<Vec<_>>()
                .concat(),
            ),
        ),
        (
            "never added",
            input(
                &[JOINING],
                &[
                    settle(),
                    later(5),
                    with(Answer::CommitLease(pb::CommitLease {
                        other: true,
                        ..Default::default()
                    })),
                    settle(),
                    later(4),
                    settle(),
                    later(5),
                    settle(),
                ],
            ),
        ),
        (
            "last numbers",
            input(
                &[MEMBER],
                &[
                    with(Answer::Ready(pb::Ready {
                        server_time: u64::MAX,
                        ..Default::default()
                    })),
                    settle(),
                    wants_entries(u64::MAX, u64::MAX),
                    wants_entries(1, u64::MAX),
                    settle(),
                    later(3),
                    settle(),
                ],
            ),
        ),
        (
            "accounts part",
            input(
                &[MEMBER],
                &[
                    settle(),
                    by(0, logged(0, "One")),
                    steps(0, STEPS, &[called(0, "Two")]),
                    // The log goes another way than the server did.
                    steps(2, STEPS, &[called(2, "One")]),
                    by(0, logged(2, "Two")),
                    settle(),
                    again(),
                    settle(),
                ],
            ),
        ),
        (
            "none kept",
            input(
                &[MEMBER],
                &[
                    settle(),
                    said(0, CHOSEN, &busy),
                    said(2, CHOSEN, &busy),
                    settle(),
                    again(),
                    // Asked first for one's own, then for the rest.
                    none_kept(),
                    none_kept(),
                    settle(),
                ],
            ),
        ),
        (
            "unfit status",
            input(&[MEMBER], &[settle(), said(1, CHOSEN, &unfit), settle()]),
        ),
        (
            "statuses",
            input(
                &[MEMBER],
                &[
                    settle(),
                    said(0, CHOSEN, &busy),
                    said(1, CHOSEN, &busy),
                    settle(),
                    said(2, CHOSEN, &busy),
                    said(1, AUTOMATIC, &away),
                    later(3),
                    settle(),
                    said(1, KEPT, &busy),
                    again(),
                    said(1, HIDDEN, &busy),
                    settle(),
                    later(3),
                    settle(),
                ],
            ),
        ),
    ]
}
