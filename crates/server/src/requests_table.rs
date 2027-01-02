//! Every request an app can make on its connection, and who may make it.
//!
//! This is the gate itself, not a description of it: `gateway.rs` refuses by
//! it before any handler runs, so a handler that forgets to ask can't be
//! reached by somebody from outside. There is no catch-all: a request without
//! a line here doesn't compile.
//!
//! What goes by a channel or a role is the handler's to check, as it depends
//! on what the request names; each line says by what. The limits of how much
//! are in `operations/allowances.rs`.

use moose_proto::v1::client_frame::Request;

/// Who may make a request at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    /// Anybody signed in to this server, for a reason the line gives.
    Anybody,
    /// Only members of the space it names.
    Members,
}

/// What a request's line says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rule {
    pub who: Who,
    /// Whether it is only about the account or the server, in space 0.
    pub of_account: bool,
    /// Whether it is answered where the space has moved away from here.
    pub once_moved: bool,
    /// Whether the home server of a person elsewhere may pass it on.
    pub relayed: bool,
}

const fn rule(who: Who) -> Rule {
    Rule {
        who,
        of_account: false,
        once_moved: false,
        relayed: false,
    }
}

impl Rule {
    const fn of_account(self) -> Self {
        Self {
            of_account: true,
            once_moved: true,
            ..self
        }
    }

    const fn once_moved(self) -> Self {
        Self {
            once_moved: true,
            ..self
        }
    }

    const fn relayed(self) -> Self {
        Self {
            relayed: true,
            ..self
        }
    }
}

const ANYBODY: Rule = rule(Who::Anybody);
const MEMBERS: Rule = rule(Who::Members);

/// The line of `request`.
#[must_use]
pub const fn of(request: &Request) -> Rule {
    match request {
        // The connection's own (`gateway.rs`, before the handlers), which
        // refuse there what they don't allow.
        Request::Auth(_) | Request::SetIdle(_) | Request::ToHub(_) => ANYBODY,
        // Not whoever was banned or suspended, which is checked there.
        Request::OpenSpace(_) => ANYBODY,
        Request::SubmitCommitPart(_) => MEMBERS,

        // Who isn't a member yet sees how long the log is, where they hold
        // an invite.
        Request::GetHead(_) => ANYBODY.once_moved().relayed(),
        Request::GetEntries(_) => MEMBERS.once_moved().relayed(),
        // Founding and joining come from outside. Each entry is judged by
        // the log's own rules (`moose_log`), for its author.
        Request::SubmitEntry(_) => ANYBODY.relayed(),
        Request::Attest(_) => MEMBERS.relayed(),
        Request::GetAttestations(_) => MEMBERS.once_moved().relayed(),
        Request::PublishIdentity(_) => MEMBERS.relayed(),
        // By the invite's code.
        Request::PreviewInvite(_) => ANYBODY,

        // By the device's place in the group.
        Request::PublishKeyPackages(_) => MEMBERS.relayed(),
        Request::ClaimKeyPackage(_) | Request::ClaimKeyPackages(_) => MEMBERS.relayed(),
        Request::SubmitCommit(_) | Request::ClaimCommit(_) => MEMBERS.relayed(),
        Request::AddAnew(_) => MEMBERS,
        Request::GetCommits(_) | Request::GetWelcome(_) | Request::GetSegments(_) => {
            MEMBERS.once_moved().relayed()
        }
        Request::GetGroups(_) => MEMBERS.once_moved().relayed(),
        Request::ClaimKeyringRequest(_) => MEMBERS.relayed(),

        // By who reads and who writes in the channel.
        Request::SendMessage(_) => MEMBERS.relayed(),
        Request::GetHistory(_) => MEMBERS.once_moved().relayed(),
        Request::GetSendTokens(_) => MEMBERS,
        // By who may look after the webhook.
        Request::GetWebhookPosts(_) => MEMBERS,
        Request::CreateUpload(_) => MEMBERS.relayed(),
        // By who uploaded it, who may have left since.
        Request::RemoveUpload(_) => ANYBODY.relayed(),
        // By who publishes in the library.
        Request::OpenSet(_) | Request::GetSets(_) | Request::DropSet(_) => MEMBERS.relayed(),

        // By who may enter the call.
        Request::JoinVoice(_) | Request::CallPresence(_) | Request::SendCallKeys(_) => {
            MEMBERS.relayed()
        }
        Request::GetVoice(_) => MEMBERS.once_moved().relayed(),

        Request::GetPresence(_) => MEMBERS.once_moved().relayed(),
        Request::SetStatus(_) => MEMBERS.relayed(),
        Request::GetStatuses(_) => MEMBERS.once_moved().relayed(),
        Request::SetWake(_) => MEMBERS.relayed(),

        // The device's own key, which it signed, for the reports of every
        // space it is in.
        Request::SetReportKey(_) => ANYBODY,
        // By who reads the channel, and who moderates it.
        Request::GetReportKeys(_) | Request::SubmitReport(_) => MEMBERS,
        Request::GetReports(_) | Request::CloseReport(_) => MEMBERS,

        Request::LeaveReport(_) | Request::GatherReports(_) => MEMBERS.once_moved(),
        // By whose device of the conversation asks.
        Request::MoveSpace(_) | Request::KeepReplica(_) => ANYBODY.of_account(),
        // The account's: a conversation depends on no community.
        Request::CreateSpace(_) => ANYBODY.of_account(),
        // By who owns or administers the server's community.
        Request::GetHostState(_) | Request::AskHost(_) => MEMBERS.of_account(),
    }
}
