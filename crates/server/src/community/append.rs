//! One transaction stores the governance log entry and all of its applicable
//! durable effects. Effect helpers borrow that transaction and leave commit
//! ownership with `commit_append`.
//!
//! The caller holds the state write lock through commit and publication or
//! reconciliation. A lost commit response is reconciled against PostgreSQL
//! before the tentative state can become visible.

use std::sync::atomic::Ordering;

use moose_crypto::keys::PublicKey;
use moose_identity::chain::{AccountState, CLOCK_SLACK};
use moose_log::community::{self, Community, Effect, EntryError, Invite};
use moose_log::permissions::Permissions;
use moose_log::wait;
use moose_proto::v1::{ErrorCode, community_entry::Change};
use moose_proto::{Message as _, v1 as pb};
use sqlx::{PgConnection, Postgres, Transaction};

use crate::account::steps::{self, Changed, LoginError, Taken};
use crate::allowances::{Allowance, Wait, What};
use crate::db;

use super::{
    ApiError, CommunityService, Failure, PendingAppend, ServerError, Stamp, backs, gone_from,
    record_presence, refused, store_key_packages,
};

const BAN_PREFIX_DAYS: i32 = 30;
/// How many people one member lets in by their invites at once, and then in a
/// day. Whoever manages the community lets in as many as come.
const JOINS: f64 = 10.0;

/// What an append did that is to be told once it is stored.
pub(super) struct Appended {
    /// The other devices whose packages it dropped on rejoin.
    pub(super) dropped: Vec<PublicKey>,
    /// The steps it brought that this server lacked.
    pub(super) steps: Option<Changed>,
}

/// What an entry means for accounts here and for who asked somebody in,
/// beside what it changes in the community.
enum Beyond {
    /// Suspends their account.
    Suspends(PublicKey),
    /// Ends that, where a ban did it.
    Resumes(PublicKey),
    /// Counts for the member who made the invite.
    AskedInBy(Maker),
}

/// Whose invite somebody joins by, where only so many may by theirs.
struct Maker {
    member: PublicKey,
    /// The invite, as `account_admissions` names it.
    code_hash: Vec<u8>,
    joins: PublicKey,
    given_back: bool,
}

/// What an entry brings for the accounts here.
pub(super) struct Brought<'a> {
    pub(super) steps: Option<pb::Account>,
    /// What the log held of that account.
    pub(super) known: Option<&'a AccountState>,
    /// Whether somebody else's word is behind it ([`backs`]).
    pub(super) backed: bool,
    /// Who hands the entry in.
    pub(super) author: &'a PublicKey,
    /// The device that signed it just now; none where it is given back.
    pub(super) device: Option<&'a PublicKey>,
    /// The password or recovery key that approved it just now, if any did.
    pub(super) approver: Option<&'a PublicKey>,
}

/// Takes the steps that an entry brings into what this server holds, by the
/// rules for every step ([`steps::take`]), and refuses an entry of a device
/// that its account doesn't list by then, or approved by a password or recovery
/// key that it has no more, even where the log here is behind.
///
/// An entry given back after a restore may bring steps that don't go with the
/// chain held here, as its person renewed the account another way since. The
/// log takes them, or whoever did that would keep all that comes after from
/// being given back. What this server holds stays, and nobody signs in by the
/// log's.
pub(super) async fn take_brought(
    tx: &mut PgConnection,
    brought: Brought<'_>,
) -> Result<Option<Changed>, Failure> {
    let mut new = None;
    if let Some(given) = &brought.steps {
        let now = crate::gateway::now_seconds();
        let taken = steps::take(&mut *tx, given, brought.known, brought.backed, now).await;
        match taken {
            Ok(Taken::Known(_)) => {}
            Ok(Taken::New(changed)) => new = Some(changed),
            Ok(Taken::Parted(_)) if brought.device.is_none() => {}
            Ok(Taken::Parted(_)) => {
                return Err(ApiError::new(
                    ErrorCode::EntryRefused,
                    "This account was changed in another way on this server. Sign in again on the device that lacks it.",
                )
                .into());
            }
            Err(LoginError::Api(e)) => return Err(e.into()),
            Err(LoginError::Server(e)) => return Err(e.into()),
        }
    }
    if let Some(device) = brought.device {
        let held = steps::of(tx, brought.author).await?;
        if { held.as_ref() }.is_some_and(|chain| chain.device(device).is_none()) {
            return Err(ApiError::new(
                ErrorCode::NotPermitted,
                "This device isn't on your account any more. Sign in again on it.",
            )
            .into());
        }
        let now = crate::gateway::now_seconds();
        if let (Some(chain), Some(approver)) = (held, brought.approver)
            && chain.which_way(approver, now).is_none()
        {
            return Err(refused(&EntryError::NotAWay).into());
        }
    }
    Ok(new)
}

/// Refuses an entry brought by somebody else that a device of `signer` signed,
/// or a password or recovery key approved, which their account here has no more,
/// even where the log is behind. After a restore such entries may be from before
/// it left, as they say.
async fn check_given_signers(
    tx: &mut PgConnection,
    signer: &PublicKey,
    entry: &pb::CommunityEntry,
) -> Result<(), Failure> {
    let device = PublicKey::from_bytes(&entry.device).map_err(|_| ApiError::malformed())?;
    let held = steps::of(&mut *tx, signer).await?;
    let Some(chain) = held else {
        return Ok(());
    };
    let approver = PublicKey::from_bytes(&entry.approver).ok();
    let replaced = approver.is_some_and(|way| chain.which_way(&way, entry.created_at).is_none());
    let left = chain.removed_at(&device);
    if left.is_none() && !replaced {
        return Ok(());
    }
    let from_before = left.is_none_or(|left| entry.created_at <= left.saturating_add(CLOCK_SLACK));
    if from_before && db::went_back_within(&mut *tx, steps::COLLECTS_DAYS).await? {
        return Ok(());
    }
    if left.is_none() {
        return Err(refused(&EntryError::NotAWay).into());
    }
    Err(ApiError::new(
        ErrorCode::NotPermitted,
        "The device that made this change isn't on its account any more.",
    )
    .into())
}

impl CommunityService {
    pub(super) async fn sync_before_append(
        &self,
        state: &mut Option<Community>,
    ) -> Result<(), ServerError> {
        if self.append_may_have_landed.load(Ordering::Relaxed) {
            self.sync_locked(state).await?;
        }
        Ok(())
    }

    pub(super) async fn stored_entry_hash(
        &self,
        sequence: u64,
    ) -> Result<Option<Vec<u8>>, sqlx::Error> {
        sqlx::query_scalar("SELECT hash FROM governance_log WHERE space = $2 AND sequence = $1")
            .bind(sequence as i64)
            .bind(self.sql_space())
            .fetch_optional(&self.pool)
            .await
    }

    /// A missing commit response or a competing writer can leave memory
    /// behind PostgreSQL. Replay durable entries before reporting their outcome.
    pub(super) async fn reconcile_append(
        &self,
        state: &mut Option<Community>,
        accepted: pb::EntryAccepted,
        error: ServerError,
    ) -> Result<pb::EntryAccepted, Failure> {
        if self.sync_locked(state).await.is_err() {
            return Err(error.into());
        }
        let Ok(Some(hash)) = self.stored_entry_hash(accepted.sequence).await else {
            return Err(error.into());
        };
        // The row can become visible between the catch-up and the hash read.
        if state
            .as_ref()
            .is_none_or(|c| c.head_sequence < accepted.sequence)
            && self.sync_locked(state).await.is_err()
        {
            return Err(error.into());
        }
        if hash == accepted.hash {
            Ok(accepted)
        } else {
            Err(refused(&EntryError::WrongPrevious).into())
        }
    }

    /// The caller publishes the tentative state only after a confirmed commit.
    pub(super) async fn commit_append(
        &self,
        append: &PendingAppend<'_>,
    ) -> Result<Appended, Failure> {
        let applied = append.applied;
        let beyond = self.beyond(append).await?;
        let mut tx = self.pool.begin().await.map_err(ServerError::from)?;
        self.hold_space(&mut tx).await?;
        match &beyond {
            Some(Beyond::Suspends(who)) => {
                crate::operator::suspend_banned(&mut tx, who).await?;
            }
            Some(Beyond::Resumes(who)) => {
                crate::operator::resume_unbanned(&mut tx, who).await?;
            }
            Some(Beyond::AskedInBy(maker)) => {
                let counted = self.space == 0
                    && crate::account::made_by_invite(&mut tx, &maker.code_hash, &maker.joins)
                        .await?;
                let taken = if counted {
                    Ok(())
                } else {
                    joins(self.space).take(&mut tx, &maker.member, 1.0).await?
                };
                if let Err(Wait(seconds)) = taken {
                    if maker.given_back {
                        // Never as a refusal, which an app takes for this
                        // server hiding changes.
                        return Err(too_many_joined(seconds).into());
                    }
                    // Not one that the app would wait for without a word.
                    let why = too_many_joined(seconds);
                    return Err(ApiError::new(ErrorCode::EntryRefused, why.message).into());
                }
            }
            None => {}
        }
        let steps = self.take_steps(&mut tx, append).await?;
        let stamp: String = sqlx::query_scalar(
            "INSERT INTO governance_log (space, sequence, hash, entry) VALUES ($4, $1, $2, $3)
             RETURNING pg_current_xact_id()::text",
        )
        .bind(applied.sequence as i64)
        .bind(applied.hash.as_slice())
        .bind(append.signed.encode_to_vec())
        .bind(self.sql_space())
        .fetch_one(&mut *tx)
        .await?;
        self.store_append_effects(&mut tx, append).await?;
        self.store_names(&mut tx, append).await?;
        let dropped = self.store_append_membership(&mut tx, append).await?;
        self.append_may_have_landed.store(true, Ordering::Relaxed);
        if let Err(lost) = tx.commit().await {
            let joined = match &applied.effect {
                Effect::MemberJoined(member) => Some((*member, dropped)),
                _ => None,
            };
            self.sync_once_stored(Stamp::given(stamp), joined);
            return Err(lost.into());
        }
        self.append_may_have_landed.store(false, Ordering::Relaxed);
        Ok(Appended { dropped, steps })
    }

    /// What `append` brings of an account's steps, through [`take_brought`].
    async fn take_steps(
        &self,
        tx: &mut PgConnection,
        append: &PendingAppend<'_>,
    ) -> Result<Option<Changed>, Failure> {
        let entry = pb::CommunityEntry::decode(append.signed.body.as_slice())
            .map_err(|_| ApiError::malformed())?;
        if append.submitted.is_none() {
            check_given_signers(tx, append.signer, &entry).await?;
        }
        let approver = PublicKey::from_bytes(&entry.approver).ok();
        let steps = match entry.change {
            Some(Change::Account(account)) => Some(account),
            Some(Change::Join(join)) => Some(pb::Account {
                account: append.signer.to_vec(),
                steps: join.steps,
            }),
            // Its chain came with its card, which the log checked.
            Some(Change::AddBot(_)) => match &append.applied.effect {
                Effect::MemberJoined(bot) => append.next.account(bot).map(|c| c.to_proto(0)),
                _ => None,
            },
            _ => None,
        };
        let whose = steps.as_ref().map(|s| PublicKey::from_bytes(&s.account));
        let whose = whose.transpose().map_err(|_| ApiError::malformed())?;
        let known = whose.as_ref().and_then(|who| append.before.account(who));
        let backed = whose.is_some_and(|who| backs(append.before, append.author, &who));
        let brought = Brought {
            steps,
            known: known.map(|known| &**known),
            backed,
            author: append.author,
            device: append.submitted.map(|(device, _)| device),
            approver: approver.as_ref(),
        };
        take_brought(tx, brought).await
    }

    /// What `append` means beside the community. Only the moderators of this
    /// server's own community have a say on its accounts.
    async fn beyond(&self, append: &PendingAppend<'_>) -> Result<Option<Beyond>, Failure> {
        let entry = pb::CommunityEntry::decode(append.signed.body.as_slice())
            .map_err(|_| ApiError::malformed())?;
        let key = |member: &[u8]| {
            PublicKey::from_bytes(member).map_err(|_| Failure::from(ApiError::malformed()))
        };
        Ok(match entry.change {
            Some(Change::Ban(ban)) if ban.suspend => {
                if self.space != 0 {
                    return Err(ApiError::new(
                        ErrorCode::NotPermitted,
                        "Accounts are suspended only from this server's own community. Ban them without that.",
                    )
                    .into());
                }
                // The log lets someone be banned who isn't here; then nobody
                // below the owner says so of the owner's account.
                let who = key(&ban.member)?;
                let before = append.before;
                if (before.is_member(&who) || before.owner == who)
                    && !before.stands_above(append.signer, &who)
                {
                    return Err(refused(&EntryError::Hierarchy).into());
                }
                Some(Beyond::Suspends(who))
            }
            Some(Change::Unban(unban)) if self.space == 0 => {
                Some(Beyond::Resumes(key(&unban.member)?))
            }
            // One given back counts too, or a member would give back what an
            // account of theirs only just signed. After a restore it waits
            // until somebody gives it back who manages the community.
            Some(Change::Join(join)) => {
                let manages = |key| manages(append.before, key);
                let named = community::invite_named(&join).ok().flatten();
                let maker = named
                    .filter(|_| !append.voucher.as_ref().is_some_and(manages))
                    .and_then(|hash| append.before.invites.get(&hash))
                    .and_then(|invite| limited_maker(append.before, invite));
                match (maker, named) {
                    (Some(member), Some(hash)) => Some(Beyond::AskedInBy(Maker {
                        member,
                        code_hash: hash.to_vec(),
                        joins: *append.signer,
                        given_back: append.submitted.is_none(),
                    })),
                    _ => None,
                }
            }
            _ => None,
        })
    }

    /// Counts an account made here with the invite `code_hash` as one who
    /// joined by it: nobody makes accounts without end that never join.
    pub(crate) async fn count_account_by(
        &self,
        tx: &mut PgConnection,
        code_hash: &[u8],
    ) -> Result<Result<(), ApiError>, sqlx::Error> {
        let maker = self
            .inspect(|c| {
                let hash: community::Hash = code_hash.try_into().ok()?;
                limited_maker(c, c.invites.get(&hash)?)
            })
            .await
            .flatten();
        let Some(maker) = maker else {
            return Ok(Ok(()));
        };
        let taken = joins(self.space).take(tx, &maker, 1.0).await?;
        Ok(taken.map_err(|Wait(seconds)| too_many_joined(seconds)))
    }

    /// The refusal of whoever would join `c` by `invite`, while as many came
    /// by its maker's invites as may for now.
    pub(super) async fn too_many_by(
        &self,
        c: &Community,
        invite: &Invite,
    ) -> Result<Option<ApiError>, sqlx::Error> {
        let Some(maker) = limited_maker(c, invite) else {
            return Ok(None);
        };
        let room = joins(self.space).room(&self.pool, &maker, 1.0).await?;
        Ok(room.err().map(|Wait(seconds)| too_many_joined(seconds)))
    }

    async fn store_append_effects(
        &self,
        tx: &mut PgConnection,
        append: &PendingAppend<'_>,
    ) -> Result<(), Failure> {
        let (applied, next, author, ip) = (append.applied, append.next, append.author, append.ip);
        let entry = pb::CommunityEntry::decode(append.signed.body.as_slice())
            .map_err(|_| ApiError::malformed())?;
        if let Some(Change::EditChannel(edit)) = &entry.change
            && edit.slowmode_seconds.is_some()
            && let Some(channel) = next.channels.get(&edit.channel)
        {
            let (seconds, now) = (channel.slowmode_seconds, crate::gateway::now_seconds());
            crate::delivery::slow::interval_set(tx, self.space, edit.channel, seconds, now).await?;
        }
        match &applied.effect {
            Effect::MemberRemoved { member, banned } => {
                let key = member.as_bytes().as_slice();
                if *banned {
                    sqlx::query(
                        "INSERT INTO ban_prefixes (space, prefix, ban_sequence, expires_at)
                         SELECT $4, prefix, $2, now() + make_interval(days => $3)
                         FROM member_presence
                         WHERE space = $4 AND identity_key = $1 AND prefix IS NOT NULL",
                    )
                    .bind(key)
                    .bind(applied.sequence as i64)
                    .bind(BAN_PREFIX_DAYS)
                    .bind(self.sql_space())
                    .execute(&mut *tx)
                    .await?;
                }
                sqlx::query("DELETE FROM attestations WHERE space = $2 AND signer = $1")
                    .bind(key)
                    .bind(self.sql_space())
                    .execute(&mut *tx)
                    .await?;
            }
            Effect::MemberJoined(member) if member == author => {
                if let Some(ip) = ip {
                    record_presence(tx, self.space, member, ip).await?;
                }
            }
            Effect::MessageDeleted {
                channel,
                message_id,
            } => {
                let space = self.sql_space();
                crate::delivery::delete_message(tx, space, *channel, message_id).await?;
            }
            _ => {}
        }
        Ok(())
    }

    async fn store_append_membership(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        append: &PendingAppend<'_>,
    ) -> Result<Vec<PublicKey>, Failure> {
        let PendingAppend {
            before,
            next,
            applied,
            submitted,
            ..
        } = *append;
        // What is kept of the status of whoever the entry takes out; and of
        // a joiner's, from an earlier membership that ended while a version
        // ran that keeps none.
        let mut without: Vec<Vec<u8>> = gone_from(before, next)
            .iter()
            .map(PublicKey::to_vec)
            .collect();
        if let Effect::MemberJoined(member) = &applied.effect {
            without.push(member.to_vec());
        }
        if !without.is_empty() {
            sqlx::query("DELETE FROM member_statuses WHERE space = $1 AND member = ANY($2)")
                .bind(self.sql_space())
                .bind(&without)
                .execute(&mut **tx)
                .await?;
        }
        // Only a member publishes packages, so any a joiner's devices have
        // here are from an earlier membership, whose app state may be gone
        // ([`store_key_packages`]). A joining device's come with the entry;
        // the others publish theirs when they connect again, so the caller
        // closes the connections of those that had any here. One whose
        // packages the hourly sweep deleted while its member was out was
        // closed then. A relayed entry (a restored log given back) is old:
        // it drops none published since.
        let mut dropped = std::collections::BTreeSet::new();
        if let (Some((device, _)), Effect::MemberJoined(member)) = (submitted, &applied.effect) {
            let rows: Vec<Vec<u8>> = sqlx::query_scalar(
                "DELETE FROM key_packages WHERE space = $2 AND device_key = ANY($1) \
                 RETURNING device_key",
            )
            .bind(
                (next.members.get(member).into_iter())
                    .flat_map(|m| m.account.devices().keys())
                    .map(|d| d.to_vec())
                    .collect::<Vec<_>>(),
            )
            .bind(self.sql_space())
            .fetch_all(&mut **tx)
            .await?;
            dropped.extend(rows.iter().filter_map(|k| PublicKey::from_bytes(k).ok()));
            dropped.remove(device);
        }
        if let Some((device, Some(p))) = submitted {
            store_key_packages(tx, self.space, device, &p.packages, &p.last_resort).await?;
        }
        Ok(dropped.into_iter().collect())
    }
}

fn joins(space: u64) -> Allowance {
    Allowance::in_space(What::Joins, space, JOINS)
}

/// Who made `invite`, where only so many may join `c` by theirs in a day.
fn limited_maker(c: &Community, invite: &Invite) -> Option<PublicKey> {
    (!c.is_conversation() && !manages(c, &invite.creator)).then_some(invite.creator)
}

fn manages(c: &Community, member: &PublicKey) -> bool {
    c.base_permissions(member)
        .contains(Permissions::MANAGE_SERVER)
}

fn too_many_joined(seconds: u64) -> ApiError {
    ApiError::new(
        ErrorCode::RateLimited,
        format!(
            "Too many people joined by this person's invites today. Try again {}, or ask someone else for an invite.",
            wait::after(seconds)
        ),
    )
}
