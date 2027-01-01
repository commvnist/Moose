//! Every request's answer and refusal reaches a handler that takes it.

use std::collections::BTreeSet;

use moose_core::keys::PublicKey;
use moose_proto::v1::{self as pb, ErrorCode, Signed};

use crate::engine::tests::member;
use crate::messages::moderation;
use crate::{Candidate, ClientError, Pending, Reply, Request, call, taken_over};

/// Adding a variant of `Pending` fails to compile here, and then the test
/// until it has a case below.
#[allow(
    clippy::unneeded_struct_pattern,
    reason = "one shape for every variant"
)]
fn name(pending: &Pending) -> &'static str {
    match pending {
        Pending::AddAnew { .. } => "AddAnew",
        Pending::AskHost { .. } => "AskHost",
        Pending::Attest { .. } => "Attest",
        Pending::Attestations { .. } => "Attestations",
        Pending::Auth { .. } => "Auth",
        Pending::Call { .. } => "Call",
        Pending::Claim { .. } => "Claim",
        Pending::Claims { .. } => "Claims",
        Pending::CloseReport { .. } => "CloseReport",
        Pending::Commit { .. } => "Commit",
        Pending::CommitPart { .. } => "CommitPart",
        Pending::Commits { .. } => "Commits",
        Pending::ControlRows { .. } => "ControlRows",
        Pending::CopyHead { .. } => "CopyHead",
        Pending::CreateSpace { .. } => "CreateSpace",
        Pending::Deletions { .. } => "Deletions",
        Pending::DropSet { .. } => "DropSet",
        Pending::Entries { .. } => "Entries",
        Pending::GatherReports { .. } => "GatherReports",
        Pending::GiveBack { .. } => "GiveBack",
        Pending::Groups { .. } => "Groups",
        Pending::Head { .. } => "Head",
        Pending::Headlines { .. } => "Headlines",
        Pending::History { .. } => "History",
        Pending::HostState { .. } => "HostState",
        Pending::Idle { .. } => "Idle",
        Pending::KeepOpen { .. } => "KeepOpen",
        Pending::KeepReplica { .. } => "KeepReplica",
        Pending::KeyringClaim { .. } => "KeyringClaim",
        Pending::Lease { .. } => "Lease",
        Pending::LeaveReport { .. } => "LeaveReport",
        Pending::LeftSegments { .. } => "LeftSegments",
        Pending::LogAhead { .. } => "LogAhead",
        Pending::LostJoin { .. } => "LostJoin",
        Pending::MoveSpace { .. } => "MoveSpace",
        Pending::Numbers { .. } => "Numbers",
        Pending::OpenSet { .. } => "OpenSet",
        Pending::OwnKeys { .. } => "OwnKeys",
        Pending::OwnKeysHead { .. } => "OwnKeysHead",
        Pending::PinLists { .. } => "PinLists",
        Pending::Posts { .. } => "Posts",
        Pending::Presence { .. } => "Presence",
        Pending::Publish { .. } => "Publish",
        Pending::PublishIdentity { .. } => "PublishIdentity",
        Pending::Relay { .. } => "Relay",
        Pending::RemoveUpload { .. } => "RemoveUpload",
        Pending::Report { .. } => "Report",
        Pending::ReportKey { .. } => "ReportKey",
        Pending::ReportKeys { .. } => "ReportKeys",
        Pending::ReportMessage { .. } => "ReportMessage",
        Pending::Reports { .. } => "Reports",
        Pending::RestartLease { .. } => "RestartLease",
        Pending::Segments { .. } => "Segments",
        Pending::Send { .. } => "Send",
        Pending::SetWake { .. } => "SetWake",
        Pending::Sets { .. } => "Sets",
        Pending::Split { .. } => "Split",
        Pending::Status { .. } => "Status",
        Pending::Statuses { .. } => "Statuses",
        Pending::Submit { .. } => "Submit",
        Pending::Thread { .. } => "Thread",
        Pending::Tokens { .. } => "Tokens",
        Pending::TokensOverdue { .. } => "TokensOverdue",
        Pending::Upload { .. } => "Upload",
        Pending::Voice { .. } => "Voice",
        Pending::WebhookPosts { .. } => "WebhookPosts",
        Pending::Welcome { .. } => "Welcome",
    }
}

fn candidate() -> Candidate {
    Candidate {
        epoch: 1,
        group: Vec::new(),
        head: None,
        sent_by: None,
        logged: 0,
    }
}

fn some_device() -> PublicKey {
    moose_core::keys::SigningKey::from_seed(&[7; 32]).public()
}

/// A request in flight, the answer it asks for, and whether it takes any
/// answer at all.
type Case = (fn() -> Pending, Option<Reply>, bool);

fn cases() -> Vec<Case> {
    vec![
        (
            || Pending::Auth,
            Some(Reply::Ready(Default::default())),
            false,
        ),
        (
            || Pending::CommitPart {
                whole: Box::new((Pending::Groups, Request::GetGroups(Default::default()))),
                bytes: Vec::new(),
                index: 0,
            },
            None,
            false,
        ),
        (
            || Pending::CreateSpace,
            Some(Reply::SpaceCreated(Default::default())),
            false,
        ),
        (
            || Pending::MoveSpace {
                from: "other.example".into(),
                space: 1,
            },
            Some(Reply::MoveState(Default::default())),
            false,
        ),
        (
            || Pending::KeepReplica {
                from: "other.example".into(),
                space: 1,
            },
            Some(Reply::ReplicaState(Default::default())),
            false,
        ),
        (
            || Pending::GatherReports { since: 1 },
            Some(Reply::GatheredReports(Default::default())),
            false,
        ),
        (
            || Pending::LeaveReport,
            Some(Reply::Ok(Default::default())),
            false,
        ),
        (
            || Pending::KeepOpen,
            Some(Reply::Ok(Default::default())),
            true,
        ),
        (
            || Pending::TokensOverdue(0),
            Some(Reply::Ok(Default::default())),
            true,
        ),
        (
            || Pending::Head,
            Some(Reply::Head(Default::default())),
            false,
        ),
        (
            || Pending::Entries,
            Some(Reply::Entries(Default::default())),
            false,
        ),
        (
            || Pending::Submit(Signed::default()),
            Some(Reply::EntryAccepted(Default::default())),
            false,
        ),
        (
            || Pending::Relay(Signed::default()),
            Some(Reply::EntryAccepted(Default::default())),
            false,
        ),
        (
            || Pending::GiveBack,
            Some(Reply::EntryAccepted(Default::default())),
            false,
        ),
        (
            || Pending::LostJoin,
            Some(Reply::Entries(Default::default())),
            false,
        ),
        (
            || Pending::OwnKeysHead,
            Some(Reply::Head(Default::default())),
            false,
        ),
        (
            || Pending::OwnKeys,
            Some(Reply::EntryAccepted(Default::default())),
            false,
        ),
        (
            || Pending::Split,
            Some(Reply::Entries(Default::default())),
            false,
        ),
        (
            || Pending::CopyHead {
                since: 1,
                reports: Vec::new(),
            },
            Some(Reply::Head(Default::default())),
            false,
        ),
        (
            || Pending::Attestations,
            Some(Reply::Attestations(Default::default())),
            false,
        ),
        (
            || Pending::Attest(Signed::default()),
            Some(Reply::Ok(Default::default())),
            false,
        ),
        (
            || Pending::Presence,
            Some(Reply::Online(Default::default())),
            false,
        ),
        (
            || Pending::HostState,
            Some(Reply::HostState(Default::default())),
            false,
        ),
        (
            || Pending::AskHost,
            Some(Reply::HostState(Default::default())),
            false,
        ),
        (
            || Pending::Statuses {
                after: Vec::new(),
                through: Vec::new(),
                held: Vec::new(),
            },
            Some(Reply::Statuses(Default::default())),
            false,
        ),
        (
            || Pending::Status {
                sealed: None,
                hidden: None,
            },
            Some(Reply::StatusKept(Default::default())),
            false,
        ),
        (|| Pending::Idle, Some(Reply::Ok(Default::default())), false),
        (
            || Pending::Voice,
            Some(Reply::Voice(Default::default())),
            false,
        ),
        (
            || Pending::Publish,
            Some(Reply::Ok(Default::default())),
            false,
        ),
        (
            || Pending::PublishIdentity,
            Some(Reply::Ok(Default::default())),
            false,
        ),
        (
            || Pending::Commits {
                slot: 1,
                searching: false,
            },
            Some(Reply::Commits(Default::default())),
            false,
        ),
        (
            || Pending::Welcome {
                slot: 1,
                candidate: candidate(),
                rest: Vec::new(),
            },
            Some(Reply::Welcome(Default::default())),
            false,
        ),
        (
            || Pending::Claim {
                slot: 1,
                device: some_device(),
            },
            Some(Reply::KeyPackage(Default::default())),
            false,
        ),
        (
            || Pending::Commit { slot: 1 },
            Some(Reply::CommitAccepted(Default::default())),
            false,
        ),
        (
            || Pending::Send {
                channel: 1,
                slot: 1,
                send_id: Vec::new(),
                hash: [0; 32],
                paid: Vec::new(),
                repeat: false,
                emptied: false,
                names_key: None,
            },
            Some(Reply::MessageAccepted(Default::default())),
            false,
        ),
        (
            || Pending::Segments {
                slot: 1,
                of: None,
                page: None,
            },
            Some(Reply::Segments(Default::default())),
            false,
        ),
        (
            || Pending::Lease { slot: 1, head: 0 },
            Some(Reply::CommitLease(Default::default())),
            false,
        ),
        (
            || Pending::Claims {
                slot: 1,
                devices: vec![some_device()],
            },
            Some(Reply::KeyPackages(Default::default())),
            false,
        ),
        (
            || Pending::AddAnew,
            Some(Reply::Ok(Default::default())),
            false,
        ),
        (
            || Pending::RestartLease { slot: 1 },
            Some(Reply::CommitLease(Default::default())),
            false,
        ),
        (
            || Pending::LeftSegments {
                slot: 1,
                channel: 1,
                tries: 0,
            },
            Some(Reply::Segments(Default::default())),
            false,
        ),
        (
            || Pending::LogAhead,
            Some(Reply::Entries(Default::default())),
            false,
        ),
        (
            || Pending::Groups,
            Some(Reply::Groups(Default::default())),
            false,
        ),
        (
            || Pending::Numbers {
                channel: 1,
                ask: taken_over::Ask::Copied,
            },
            Some(Reply::Messages(Default::default())),
            false,
        ),
        (
            || Pending::ControlRows { channel: 1 },
            Some(Reply::Messages(Default::default())),
            false,
        ),
        (
            || Pending::History {
                channel: 1,
                back: None,
            },
            Some(Reply::Messages(Default::default())),
            false,
        ),
        (
            || Pending::Posts {
                channel: 1,
                before: 0,
                newest: false,
            },
            Some(Reply::Messages(Default::default())),
            false,
        ),
        (
            || Pending::Thread {
                channel: 1,
                root: 1,
                before: 0,
            },
            Some(Reply::Messages(Default::default())),
            false,
        ),
        (
            || Pending::Headlines {
                channel: 1,
                roots: vec![1],
                before: 0,
                page: 1,
            },
            Some(Reply::Messages(Default::default())),
            false,
        ),
        (
            || Pending::PinLists {
                channel: 1,
                page: 1,
            },
            Some(Reply::Messages(Default::default())),
            false,
        ),
        (
            || Pending::KeyringClaim {
                channel: 1,
                message: 1,
                asker: some_device(),
                answer: Box::default(),
                unclaimed: false,
            },
            Some(Reply::Ok(Default::default())),
            false,
        ),
        (
            || Pending::Call(call::PendingCall::Token { channel: 1 }),
            Some(Reply::VoiceToken(Default::default())),
            false,
        ),
        (
            || Pending::Call(call::PendingCall::Presence),
            Some(Reply::Ok(Default::default())),
            false,
        ),
        (
            || Pending::Call(call::PendingCall::Keys { channel: 1 }),
            Some(Reply::CallKeysSent(Default::default())),
            false,
        ),
        (
            || Pending::Call(call::PendingCall::Gone),
            Some(Reply::Ok(Default::default())),
            true,
        ),
        (
            || Pending::Upload {
                handle: 1,
                sealed: None,
            },
            Some(Reply::UploadReady(Default::default())),
            false,
        ),
        (
            || Pending::RemoveUpload,
            Some(Reply::Ok(Default::default())),
            false,
        ),
        (
            || Pending::SetWake,
            Some(Reply::Ok(Default::default())),
            false,
        ),
        (
            || Pending::OpenSet { handle: 1 },
            Some(Reply::SetOpened(Default::default())),
            false,
        ),
        (
            || Pending::Sets { channel: 1 },
            Some(Reply::Sets(Default::default())),
            false,
        ),
        (
            || Pending::DropSet,
            Some(Reply::Ok(Default::default())),
            false,
        ),
        (
            || Pending::ReportKey,
            Some(Reply::Ok(Default::default())),
            false,
        ),
        (
            || Pending::Reports,
            Some(Reply::Reports(Default::default())),
            false,
        ),
        (
            || Pending::CloseReport,
            Some(Reply::Ok(Default::default())),
            false,
        ),
        (
            || Pending::ReportMessage(moderation::Filing::on(1)),
            Some(Reply::Messages(Default::default())),
            false,
        ),
        (
            || Pending::ReportKeys(moderation::Filing::on(1), Vec::new()),
            Some(Reply::ReportKeys(Default::default())),
            false,
        ),
        (
            || Pending::Report {
                channel: 1,
                message: 1,
                reached: 1,
                moderators: 1,
            },
            Some(Reply::Ok(Default::default())),
            false,
        ),
        (
            || Pending::WebhookPosts,
            Some(Reply::WebhookPosts(Default::default())),
            false,
        ),
        (
            || Pending::Deletions {
                channel: 1,
                after: 0,
                stuck: 0,
                from: None,
            },
            Some(Reply::Messages(Default::default())),
            false,
        ),
        (
            || Pending::Tokens,
            Some(Reply::SendTokens(Default::default())),
            false,
        ),
    ]
}

#[test]
fn every_request_has_its_answer_and_refusal_taken() {
    let mut seen = BTreeSet::new();
    for (pending, right, any) in cases() {
        let of = name(&pending());
        seen.insert(of);
        if let Some(right) = right {
            let (mut e, _) = member();
            let taken = e.answered(pending(), right);
            assert!(taken.is_ok(), "{of} answered: {taken:?}");
        }
        if !any {
            let (mut e, _) = member();
            let wrong = Reply::Error(pb::Error::default());
            let taken = e.answered(pending(), wrong);
            assert!(
                matches!(taken, Err(ClientError::Malformed)),
                "{of} given another answer: {taken:?}"
            );
        }
        for code in [ErrorCode::Internal, ErrorCode::NotPermitted] {
            let (mut e, _) = member();
            let refusal = pb::Error {
                code: code as i32,
                message: "no".into(),
                ..Default::default()
            };
            let taken = e.failed(pending(), refusal);
            assert!(taken.is_ok(), "{of} refused: {taken:?}");
        }
    }
    assert_eq!(seen.len(), 67, "a variant has no case: {seen:?}");
}
