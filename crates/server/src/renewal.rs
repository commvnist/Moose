//! Tokens for sending without a name (sealed.rs) outlast an account that was
//! suspended or deleted here, by up to an hour and five minutes: they name
//! nobody, so they can't be told apart, and only an entry in the log ends
//! those of before. This server can't write one. It asks the apps of members
//! who manage the community to, until one did: the entry is an empty
//! `SetCommunity`, after which everybody's app fetches tokens anew.
//!
//! Nothing but the asking comes from here. An app writes none once the log
//! holds six of the last hour, whatever it is asked (moose-client,
//! renewing.rs). Any member can go on removing devices of theirs, so those
//! never use up what a suspension needs: see [`FOR_DEVICES`].

use std::time::Duration;

use moose_crypto::tokens::PERIOD_SECONDS;
use moose_log::permissions::Permissions;
use moose_proto::v1 as pb;
use sha2::{Digest as _, Sha256};

use crate::App;
use crate::community::CommunityService;
use crate::error::ServerError;
use crate::operator::keys_of;

/// How long tokens may still be spent: their hour, and five minutes after it.
const SPENT_WITHIN: u64 = PERIOD_SECONDS + crate::sealed::HOUR_BEFORE_SECONDS;
/// How often it is looked into: someone who may write one may come online, a
/// notice of a suspension may be lost, or a device be removed of many.
const EVERY: Duration = Duration::from_secs(60);
/// For a removed device an entry is asked for only while the last hour has
/// fewer than this, of the six that apps write in one.
const FOR_DEVICES: usize = 2;

impl CommunityService {
    /// Whether a member's account ended here, or a member removed a device
    /// without the log's saying so, and tokens of theirs may still be spent.
    async fn tokens_outlast_someone(&self, now: u64) -> Result<bool, ServerError> {
        // An app waits a second at least before it writes the entry.
        let since = self
            .rights_moved_at(now.saturating_sub(SPENT_WITHIN))
            .await?;
        let ended = crate::operator::ended_since(&self.pool, since).await?;
        let is_ended = |c: &moose_log::community::Community| {
            c.members.iter().any(|(who, member)| {
                let keys = keys_of(who, Some(&member.identity));
                keys.iter()
                    .any(|k| ended.contains(&Sha256::digest(k.as_bytes())[..]))
            })
        };
        if !ended.is_empty() && self.inspect(is_ended).await.unwrap_or(false) {
            return Ok(true);
        }
        let spent_since = now.saturating_sub(SPENT_WITHIN);
        Ok(self.removed_unsaid_since(spent_since).await?
            && self.renewals_since(now.saturating_sub(3600)).await? < FOR_DEVICES)
    }
}

/// Asks the apps connected here of those who may, in each community that
/// lives here, if there is a need.
pub(crate) async fn ask(app: &App) -> Result<(), ServerError> {
    ask_in(app, &app.community).await?;
    for hosted in app.spaces.communities().await {
        ask_in(app, &hosted).await?;
    }
    Ok(())
}

async fn ask_in(app: &App, community: &CommunityService) -> Result<(), ServerError> {
    if !community
        .tokens_outlast_someone(crate::gateway::now_seconds())
        .await?
    {
        return Ok(());
    }
    let managers = community
        .inspect(|c| {
            let may = |who: &&moose_crypto::keys::PublicKey| {
                c.base_permissions(who).contains(Permissions::MANAGE_SERVER)
            };
            c.members.keys().filter(may).copied().collect()
        })
        .await
        .unwrap_or_default();
    app.events.send_here(crate::Outgoing::to_these(
        community.space(),
        managers,
        pb::event::Event::RenewRights(pb::RenewRights {}),
    ));
    Ok(())
}

pub(crate) async fn watch(app: &App) {
    let mut tick = tokio::time::interval(EVERY);
    loop {
        tick.tick().await;
        if let Err(e) = ask(app).await {
            tracing::warn!(error = %e, "looking for tokens of ended accounts failed; trying again in a minute");
        }
    }
}
