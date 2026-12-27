//! Tokens for sending without a name (sealed.rs) outlast an account that was
//! suspended or deleted here, by up to an hour and five minutes: they name
//! nobody, so they can't be told apart, and only an entry in the log ends
//! those of before. This server can't write one. It asks the apps of members
//! who manage the community to, until one did: the entry is an empty
//! `SetCommunity`, after which everybody's app fetches tokens anew.
//!
//! Nothing but the asking comes from here. An app writes no more than one in
//! ten minutes whatever it is asked (moose-client, renewing.rs).

use std::time::Duration;

use moose_core::permissions::Permissions;
use moose_core::tokens::PERIOD_SECONDS;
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

impl CommunityService {
    /// Whether a member's account ended here, or a member removed a device
    /// without the log's saying so, and tokens of theirs may still be spent.
    async fn tokens_outlast_someone(&self, now: u64) -> Result<bool, ServerError> {
        let since = self
            .rights_moved_at(now.saturating_sub(SPENT_WITHIN))
            .await?;
        // An app waits a second at least before it writes the entry.
        if self.removed_unsaid_since(since as i64).await? {
            return Ok(true);
        }
        let ended = crate::operator::ended_since(&self.pool, since).await?;
        if ended.is_empty() {
            return Ok(false);
        }
        let is_ended = |c: &moose_core::community::Community| {
            c.members.iter().any(|(who, member)| {
                let keys = keys_of(who, Some(&member.identity));
                keys.iter()
                    .any(|k| ended.contains(&Sha256::digest(k.as_bytes())[..]))
            })
        };
        Ok(self.inspect(is_ended).await.unwrap_or(false))
    }
}

/// Asks the apps connected here of those who may, if there is a need.
pub(crate) async fn ask(app: &App) -> Result<(), ServerError> {
    let community = &app.community;
    if !community
        .tokens_outlast_someone(crate::gateway::now_seconds())
        .await?
    {
        return Ok(());
    }
    let managers = community
        .inspect(|c| {
            let may = |who: &&moose_core::keys::PublicKey| {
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
