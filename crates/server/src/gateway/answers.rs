//! What each request is answered with.

use std::net::IpAddr;
use std::sync::Arc;

use axum::extract::ws::Message as WsMessage;
use moose_crypto::keys::PublicKey;
use moose_log::community::{adds_bots, entry_hash, open_entry};
use moose_proto::v1::{self as pb, ErrorCode, client_frame::Request, response::Result as Reply};

use super::frames::To;
use super::now_seconds;
use crate::App;
use crate::account::steps::{self, LoginError, Session};
use crate::community::{CommunityService, Failure};
use crate::delivery::Reader;
use crate::error::{ApiError, ServerError};
use crate::requests_table::{self, Who};

fn bots_off() -> ApiError {
    ApiError::new(
        ErrorCode::NotPermitted,
        "This server doesn't take bots. Its owner can turn them on with: sudo moose set MOOSE_BOTS=yes",
    )
}

/// Answers one request about `community`'s space (the community, or a
/// conversation the connection opened). `ip` is where it comes from, and
/// nothing on a line, where that is noted with nobody.
pub(super) async fn handle(
    app: &Arc<App>,
    community: &CommunityService,
    to: To,
    session: &Session,
    ip: Option<IpAddr>,
    id: u64,
    request: Option<Request>,
) -> WsMessage {
    let Some(request) = request else {
        return to.error(id, &ApiError::malformed(), "empty request");
    };
    let rule = requests_table::of(&request);
    if rule.of_account && to.0 != 0 {
        return to.error(id, &ApiError::malformed(), "for space 0 alone");
    }
    if rule.who == Who::Members && !community.is_member(&session.identity).await {
        return to.error(id, &ApiError::not_a_member(), "asked by a non-member");
    }
    match request {
        Request::OpenSpace(_) => to.error(id, &ApiError::malformed(), "open space handled above"),
        Request::SubmitCommitPart(_) => {
            to.error(id, &ApiError::malformed(), "commit part handled above")
        }
        Request::OpenLine(_) | Request::OpenSpaces(_) => {
            to.error(id, &ApiError::malformed(), "for a line alone")
        }
        Request::OpenSet(o) => {
            match crate::media::sets::open(app, community, session, &o, now_seconds()).await {
                Ok(opened) => to.reply(id, Reply::SetOpened(opened)),
                Err(f) => to.failure(id, f),
            }
        }
        Request::GetSets(g) => {
            match crate::media::sets::unfinished(app, community, session, g.channel).await {
                Ok(sets) => to.reply(id, Reply::Sets(sets)),
                Err(f) => to.failure(id, f),
            }
        }
        Request::DropSet(d) => {
            match crate::media::sets::drop_set(app, community, session, &d.set).await {
                Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
                Err(f) => to.failure(id, f),
            }
        }
        Request::SetStatus(s) => {
            let shown = s.hidden == Some(false);
            match crate::status::set(app, community, &session.identity, s).await {
                Ok(kept) => {
                    if shown {
                        crate::presence::said_shown(app, session.identity).await;
                    }
                    to.reply(id, Reply::StatusKept(kept))
                }
                Err(f) => to.failure(id, f),
            }
        }
        Request::GetStatuses(g) => {
            match crate::status::page(app, community, &session.identity, g).await {
                Ok(statuses) => to.reply(id, Reply::Statuses(statuses)),
                Err(f) => to.failure(id, f),
            }
        }
        Request::SetIdle(_) => to.error(
            id,
            &ApiError::malformed(),
            "set idle outside a connection's space 0",
        ),
        Request::GetHostState(_) => {
            if community.is_owner(&session.identity).await {
                return to.reply(
                    id,
                    Reply::HostState(Box::new(crate::host::state(app).await)),
                );
            }
            if community.administers(&session.identity).await {
                let needs = crate::trouble::needs_owner(app).await;
                return to.reply(id, Reply::HostState(Box::new(needs)));
            }
            let e = ApiError::new(
                ErrorCode::NotPermitted,
                "Only the owner of this server's community is told how its machine is doing.",
            );
            to.error(id, &e, "host state asked by another")
        }
        Request::AskHost(a) => {
            if !community.is_owner(&session.identity).await {
                let e = ApiError::new(
                    ErrorCode::NotPermitted,
                    "Only the owner of this server's community can ask that of its machine.",
                );
                return to.error(id, &e, "host asked by another");
            }
            match crate::asks::ask(app, a.wish).await {
                Ok(()) => to.reply(
                    id,
                    Reply::HostState(Box::new(crate::host::state(app).await)),
                ),
                Err(f) => to.failure(id, f),
            }
        }
        Request::CreateSpace(c) => {
            let Ok(kind) = pb::SpaceKind::try_from(c.kind) else {
                return to.error(id, &ApiError::malformed(), "unknown space kind");
            };
            match app.spaces.create(&session.identity, kind).await {
                Ok(space) => to.reply(id, Reply::SpaceCreated(pb::SpaceCreated { space })),
                Err(f) => to.failure(id, f),
            }
        }
        Request::Auth(_) => to.error(
            id,
            &ApiError::new(
                ErrorCode::Malformed,
                "This connection is already signed in.",
            ),
            "second auth",
        ),
        Request::GetHead(g) => match community.head_for_invite(&g.invite_code_hash).await {
            Some(head) => to.reply(id, Reply::Head(head)),
            None => to.reply(id, Reply::Head(pb::Head::default())),
        },
        Request::PreviewInvite(p) => {
            let now = now_seconds();
            let preview = if to.0 == 0 {
                let asker = Some(&session.identity);
                crate::account::preview_invite(app, &p.code_hash, asker, now).await
            } else {
                Ok(community.preview_invite(&p.code_hash, false, now).await)
            };
            match preview {
                Ok(Ok(preview)) => to.reply(id, Reply::InvitePreview(preview)),
                Ok(Err(e)) => to.error(id, &e, "preview"),
                Err(e) => to.error(id, &ApiError::failed(&e), &e.to_string()),
            }
        }
        Request::GetEntries(g) => match community
            .entries(&session.identity, &session.device, &g)
            .await
        {
            Ok(entries) => to.reply(id, Reply::Entries(entries)),
            Err(f) => to.failure(id, f),
        },
        Request::GiveLost(g) => match community
            .give_lost(&session.identity, &g.entries, &g.names)
            .await
        {
            Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
            Err(f) => to.failure(id, f),
        },
        Request::GetLost(g) => match community.lost(&session.identity, g.skip).await {
            Ok(entries) => to.reply(id, Reply::Entries(entries)),
            Err(f) => to.failure(id, f),
        },
        Request::GetNames(g) => match community.names(&session.identity, &g.hashes).await {
            Ok(names) => to.reply(id, Reply::Names(names)),
            Err(f) => to.failure(id, f),
        },
        Request::GiveNames(g) => match community.give_names(&session.identity, &g.names).await {
            Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
            Err(f) => to.failure(id, f),
        },
        Request::SubmitEntry(s) => {
            let Some(entry) = s.entry else {
                return to.error(id, &ApiError::malformed(), "no entry");
            };
            // A change given back that this server's own rules refuse waits
            // (CommunityService::put_off).
            let given_back = s.relay.is_some();
            let refuse = async |f: Failure| match f {
                Failure::Refused(why) if given_back => {
                    let waits = community.put_off(&entry, now_seconds()).await;
                    to.error(id, &waits, &why.message)
                }
                f => to.failure(id, f),
            };
            if given_back && community.refused_lately(&entry_hash(&entry), now_seconds()) {
                let waits = community.put_off(&entry, now_seconds()).await;
                return to.error(id, &waits, "refused lately");
            }
            // Nobody passes on what someone signed since their account here
            // was suspended or deleted. What they signed before goes back.
            if given_back && let Ok((change, signer)) = open_entry(&entry) {
                match crate::operator::shut_out_since(&app.pool, &signer).await {
                    Ok(Some((why, since))) if change.created_at >= since => {
                        return refuse(why.into()).await;
                    }
                    Ok(_) => {}
                    Err(e) => return to.failure(id, ServerError::from(e).into()),
                }
            }
            if !app.config.bots && open_entry(&entry).is_ok_and(|(e, _)| adds_bots(&e)) {
                return refuse(bots_off().into()).await;
            }
            let was_member = community.is_member(&session.identity).await;
            let result = community
                .submit(
                    &session.identity,
                    &session.device,
                    &entry,
                    &s.names,
                    &s.claim_token,
                    s.relay.as_ref(),
                    s.key_packages.as_ref(),
                    ip.filter(|_| app.config.network_bans),
                    now_seconds(),
                )
                .await;
            for steps in community.steps_moved() {
                steps.tell(app).await;
            }
            match result {
                Ok(accepted) => {
                    // Presence goes only to a space's members, so one who
                    // joins on this connection is shown online from now.
                    if !was_member && community.is_member(&session.identity).await {
                        crate::presence::joined(app, community, session.identity).await;
                    }
                    // The entry may take away someone's right to a call.
                    app.calls.recheck(community.space(), None);
                    to.reply(id, Reply::EntryAccepted(accepted))
                }
                Err(f) => to.failure(id, f),
            }
        }
        Request::PublishKeyPackages(p) => {
            match app
                .delivery
                .publish_key_packages(community, session, &p.packages, &p.last_resort)
                .await
            {
                Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
                Err(f) => to.failure(id, f),
            }
        }
        Request::ClaimKeyPackage(c) => {
            let Ok(device) = PublicKey::from_bytes(&c.device_key) else {
                return to.error(id, &ApiError::malformed(), "bad device key");
            };
            match app
                .delivery
                .claim_key_package(community, session, &device)
                .await
            {
                Ok(package) => to.reply(id, Reply::KeyPackage(package)),
                Err(f) => to.failure(id, f),
            }
        }
        Request::ClaimKeyPackages(c) => {
            match app
                .delivery
                .claim_key_packages(community, session, &c.device_keys)
                .await
            {
                Ok(packages) => to.reply(id, Reply::KeyPackages(packages)),
                Err(f) => to.failure(id, f),
            }
        }
        Request::SendCallKeys(sent) => {
            match app
                .delivery
                .pass_call_keys(community, session, &sent, now_seconds())
                .await
            {
                Ok(sent) => to.reply(id, Reply::CallKeysSent(sent)),
                Err(f) => to.failure(id, f),
            }
        }
        Request::SubmitCommit(c) => {
            match app
                .delivery
                .submit_commit(community, session, &c, now_seconds())
                .await
            {
                Ok(accepted) => to.reply(id, Reply::CommitAccepted(accepted)),
                Err(f) => to.failure(id, f),
            }
        }
        Request::GetCommits(g) => match app.delivery.commits(community, session, &g).await {
            Ok(commits) => to.reply(id, Reply::Commits(commits)),
            Err(f) => to.failure(id, f),
        },
        Request::SendMessage(m) => {
            match app
                .delivery
                .send(
                    community,
                    crate::delivery::Sender::Signed(session),
                    &m,
                    now_seconds(),
                )
                .await
            {
                Ok((accepted, _)) => {
                    crate::push::after_message(
                        app,
                        community,
                        crate::community::Mentioner::Known(&session.identity),
                        &m,
                        now_seconds(),
                    )
                    .await;
                    to.reply(id, Reply::MessageAccepted(accepted))
                }
                Err(f) => to.failure(id, f),
            }
        }
        Request::SetWake(w) => match crate::push::set_wake(app, community, session, &w).await {
            Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
            Err(f) => to.failure(id, f),
        },
        Request::CreateUpload(c) => {
            match app
                .media
                .create(
                    app,
                    community,
                    crate::media::Uploader::Signed(session),
                    app.community.is_member(&session.identity).await,
                    &c,
                    now_seconds(),
                )
                .await
            {
                Ok(ready) => to.reply(id, Reply::UploadReady(ready)),
                Err(f) => to.failure(id, f),
            }
        }
        Request::RemoveUpload(r) => match app
            .media
            .remove(&app.media.shares.uploaders.marks(&session.identity), &r)
            .await
        {
            Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
            Err(f) => to.failure(id, f),
        },
        Request::GetWelcome(w) => match app.delivery.welcome(community, session, &w).await {
            Ok(welcome) => to.reply(id, Reply::Welcome(welcome)),
            Err(f) => to.failure(id, f),
        },
        Request::ClaimCommit(c) => match app
            .delivery
            .claim_commit(community, session, &c, now_seconds())
            .await
        {
            Ok(lease) => to.reply(id, Reply::CommitLease(lease)),
            Err(f) => to.failure(id, f),
        },
        Request::AddAnew(a) => match app.delivery.add_anew(community, session, &a).await {
            Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
            Err(f) => to.failure(id, f),
        },
        Request::GetSegments(g) => match app.delivery.segments(community, session, &g).await {
            Ok(segments) => to.reply(id, Reply::Segments(segments)),
            Err(f) => to.failure(id, f),
        },
        Request::GetGroups(g) => {
            let groups = if g.at == 0 {
                community.groups().await.0
            } else {
                match community.groups_at(g.at).await {
                    Some(groups) => groups,
                    None => return to.error(id, &ApiError::malformed(), "groups past the head"),
                }
            };
            let groups = groups
                .into_iter()
                .map(|(group, channels)| pb::GroupChannels { group, channels })
                .collect();
            to.reply(id, Reply::Groups(pb::Groups { groups }))
        }
        Request::SetReportKey(k) => match app.reports.set_key(session, &k).await {
            Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
            Err(f) => to.failure(id, f),
        },
        Request::GetReportKeys(g) => {
            match app
                .reports
                .keys(community, session, &g, now_seconds())
                .await
            {
                Ok(keys) => to.reply(id, Reply::ReportKeys(keys)),
                Err(f) => to.failure(id, f),
            }
        }
        Request::GetSendTokens(g) => {
            match crate::sealed::issue(app, community, session, &g, now_seconds()).await {
                Ok(tokens) => to.reply(id, Reply::SendTokens(tokens)),
                Err(f) => to.failure(id, f),
            }
        }
        Request::SubmitReport(r) => {
            match app
                .reports
                .submit(community, session, &r, now_seconds())
                .await
            {
                Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
                Err(f) => to.failure(id, f),
            }
        }
        Request::GetReports(g) => match app
            .reports
            .list(community, session, &g, now_seconds())
            .await
        {
            Ok(reports) => to.reply(id, Reply::Reports(reports)),
            Err(f) => to.failure(id, f),
        },
        Request::CloseReport(c) => {
            match app
                .reports
                .close(community, session, &c, now_seconds())
                .await
            {
                Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
                Err(f) => to.failure(id, f),
            }
        }
        Request::GetHistory(h) => match Reader::in_conversation(community, session, &h) {
            Err(e) => to.error(id, &e, "history on a connection"),
            Ok(reader) => {
                let read = app.delivery.history(community, &reader, &h, now_seconds());
                match read.await {
                    Ok(messages) => to.reply(id, Reply::Messages(messages)),
                    Err(f) => to.failure(id, f),
                }
            }
        },
        Request::ClaimKeyringRequest(k) => {
            match app
                .delivery
                .claim_keyring_request(community, session, &k)
                .await
            {
                Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
                Err(f) => to.failure(id, f),
            }
        }
        Request::GetAttestations(_) => match community.attestations().await {
            Ok(a) => to.reply(id, Reply::Attestations(a)),
            Err(f) => to.failure(id, f),
        },
        Request::JoinVoice(j) => {
            match app
                .calls
                .join(app, community, session, &j, now_seconds())
                .await
            {
                Ok(token) => to.reply(id, Reply::VoiceToken(token)),
                Err(e) => to.error(id, &e, "join voice refused"),
            }
        }
        Request::GetVoice(_) => match app.calls.voice(app, community, &session.device).await {
            Ok(voice) => to.reply(id, Reply::Voice(voice)),
            Err(e) => to.error(id, &ApiError::failed(&e), &e.to_string()),
        },
        Request::GetPresence(_) => {
            let identities = crate::presence::online(app, community)
                .await
                .into_iter()
                .map(|k| k.as_bytes().to_vec())
                .collect();
            to.reply(id, Reply::Online(pb::Online { identities }))
        }
        Request::Attest(a) => {
            let Some(attestation) = a.attestation else {
                return to.error(id, &ApiError::malformed(), "no attestation");
            };
            match community
                .attest(
                    &session.identity,
                    &session.device,
                    &attestation,
                    now_seconds(),
                )
                .await
            {
                Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
                Err(f) => to.failure(id, f),
            }
        }
        Request::GetSteps(g) => {
            let Ok(account) = PublicKey::from_bytes(&g.account) else {
                return to.error(id, &ApiError::malformed(), "no account");
            };
            match steps::held(&app.pool, &account).await {
                Ok(chain) => to.reply(
                    id,
                    Reply::Account(match chain {
                        Some(chain) => chain.to_proto(g.skip as usize),
                        None => pb::Account {
                            account: g.account,
                            steps: Vec::new(),
                        },
                    }),
                ),
                Err(e) => to.failure(id, e.into()),
            }
        }
        Request::GiveSteps(g) => {
            let Some(account) = g.account else {
                return to.error(id, &ApiError::malformed(), "no steps");
            };
            match steps::give(app, &session.identity, &account, now_seconds()).await {
                Ok(further) => to.reply(id, Reply::Account(further)),
                Err(LoginError::Api(e)) => to.error(id, &e, "steps refused"),
                Err(LoginError::Server(e)) => to.failure(id, e.into()),
            }
        }
    }
}
