//! Every request an app can make on its connection, and who may make it.
//!
//! This is the gate itself, not a description of it: `gateway/answers.rs` refuses by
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
    /// Whether it can be made on a line (`gateway/line.rs`), which says no
    /// account: what needs one, or a place in the community, can't.
    pub on_line: bool,
}

const fn rule(who: Who) -> Rule {
    Rule {
        who,
        of_account: false,
        on_line: false,
    }
}

impl Rule {
    const fn of_account(self) -> Self {
        Self {
            of_account: true,
            ..self
        }
    }

    const fn on_line(self) -> Self {
        Self {
            on_line: true,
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
        // The connection's own (`gateway/signed.rs`, before the handlers), which
        // refuse there what they don't allow.
        Request::Auth(_) | Request::SetIdle(_) => ANYBODY,
        // A line's own (`gateway/line.rs`), which answers them itself.
        Request::OpenLine(_) | Request::OpenSpaces(_) => ANYBODY,
        // Not whoever was banned or suspended, which is checked there.
        Request::OpenSpace(_) => ANYBODY,
        Request::SubmitCommitPart(_) => MEMBERS.on_line(),

        // Who isn't a member yet sees how long the log is, where they hold
        // an invite.
        Request::GetHead(_) => ANYBODY.on_line(),
        Request::GetEntries(_) => MEMBERS.on_line(),
        Request::GiveLost(_) | Request::GetLost(_) => MEMBERS.on_line(),
        // By who may see each name now.
        Request::GetNames(_) | Request::GiveNames(_) => MEMBERS.on_line(),
        // Founding and joining come from outside. Each entry is judged by
        // the log's own rules (`moose_log`), for its author.
        Request::SubmitEntry(_) => ANYBODY.on_line(),
        Request::Attest(_) => MEMBERS.on_line(),
        Request::GetAttestations(_) => MEMBERS.on_line(),
        // Chains are for everybody who signed in, and steps prove themselves.
        Request::GetSteps(_) | Request::GiveSteps(_) => ANYBODY,
        // By the invite's code.
        Request::PreviewInvite(_) => ANYBODY,

        // By the device's place in the group.
        Request::PublishKeyPackages(_) => MEMBERS.on_line(),
        Request::ClaimKeyPackage(_) | Request::ClaimKeyPackages(_) => MEMBERS.on_line(),
        Request::SubmitCommit(_) | Request::ClaimCommit(_) => MEMBERS.on_line(),
        Request::AddAnew(_) => MEMBERS.on_line(),
        Request::GetCommits(_) | Request::GetWelcome(_) | Request::GetSegments(_) => {
            MEMBERS.on_line()
        }
        Request::GetGroups(_) => MEMBERS.on_line(),
        // By who may read the channel's history.
        Request::PutKeyLinks(_) => MEMBERS.on_line(),

        // By who reads and who writes in the channel.
        Request::SendMessage(_) => MEMBERS.on_line(),
        // In a conversation alone: the community is read by a pass
        // (`sealed::pass`), signed in by nobody. Links are looked at so there
        // too.
        Request::GetHistory(_) | Request::GetKeyLinks(_) => MEMBERS.on_line(),
        // Members, but for those that are an account's, which the handler tells
        // apart.
        Request::GetSendTokens(_) => ANYBODY,
        Request::CreateUpload(_) => MEMBERS.on_line(),
        // By who uploaded it, who may have left since.
        Request::RemoveUpload(_) => ANYBODY.on_line(),
        // Taken from nobody here: who publishes doesn't say who they are
        // (`media::sets`, by `POST /v1/sealed`).
        Request::OpenSet(_) | Request::GetSets(_) | Request::DropSet(_) => MEMBERS,

        // By who may enter the call.
        Request::JoinVoice(_) | Request::SendCallKeys(_) => MEMBERS.on_line(),
        Request::GetVoice(_) => MEMBERS.on_line(),

        Request::GetPresence(_) => MEMBERS,
        Request::SetStatus(_) => MEMBERS,
        Request::GetStatuses(_) => MEMBERS,

        // The device's own, for all its spaces together.
        Request::SetTags(_) => ANYBODY.of_account(),
        // By what it shows, for what.
        Request::WakeTags(_) => MEMBERS,

        // The device's own key, which it signed, for the reports of every
        // space it is in.
        Request::SetReportKey(_) => ANYBODY,
        // By who reads the channel, and who moderates it.
        Request::GetReportKeys(_) => MEMBERS,
        // Only with no connection (`delivery/sealed/post.rs`), and refused here.
        Request::SubmitReport(_) | Request::GetProfiles(_) => MEMBERS,
        Request::GetReports(_) | Request::CloseReport(_) => MEMBERS,

        // The account's: a conversation depends on no community.
        Request::CreateSpace(_) => ANYBODY.of_account(),
        // By who owns or administers the server's community.
        Request::GetHostState(_) | Request::AskHost(_) => MEMBERS.of_account(),
    }
}
