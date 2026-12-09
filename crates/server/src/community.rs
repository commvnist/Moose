//! The community's signed log on this server: every entry is checked by the
//! shared core's replay before it is stored, and the replayed state is kept
//! in memory.
//!
//! One process writes the log. Appends are serialised by the state lock and
//! the table's primary key, so two writers can never store two entries at
//! one sequence.

use std::net::IpAddr;

use comvoip_core::community::{self, Community, Effect, EntryError, Hash, Invite};
use comvoip_core::identity::KnownIdentity;
use comvoip_core::keys::PublicKey;
use comvoip_proto::Message;
use comvoip_proto::v1::{self as pb, ErrorCode, Signed, community_entry::Change};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::sync::Arc;

use tokio::sync::{RwLock, broadcast};

use crate::db;
use crate::error::{ApiError, ServerError};

/// How far an entry's own time may be from the server's clock.
pub const MAX_CLOCK_SKEW_SECONDS: u64 = 300;
pub const MAX_ENTRIES_PER_PAGE: u32 = 500;
const BAN_PREFIX_DAYS: i32 = 30;
const CLAIM_TOKEN: &str = "claim_token_sha256";

pub struct CommunityService {
    pool: PgPool,
    state: RwLock<Option<Community>>,
    events: broadcast::Sender<Arc<pb::Event>>,
}

/// The invite a code hash names, if it can still be used at `now`.
fn valid_invite<'a>(c: &'a Community, code_hash: &[u8], now: u64) -> Result<&'a Invite, ApiError> {
    let hash: Hash = code_hash.try_into().map_err(|_| ApiError::malformed())?;
    let invite = c
        .invites
        .get(&hash)
        .ok_or_else(|| refused(&EntryError::NotFound("invite")))?;
    let expired = invite.expires_at != 0 && now > invite.expires_at;
    let used_up = invite.max_uses != 0 && invite.uses >= invite.max_uses;
    if invite.revoked || expired || used_up {
        return Err(refused(&EntryError::Invalid(
            "the invite is no longer valid",
        )));
    }
    Ok(invite)
}

/// The network a ban extends to: the /64 of an IPv6 address, or the IPv4
/// address itself.
pub fn prefix(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => format!("{v4}/32"),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => format!("{v4}/32"),
            None => {
                let s = v6.segments();
                format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
            }
        },
    }
}

fn refused(e: &EntryError) -> ApiError {
    match e {
        EntryError::WrongSequence { .. } | EntryError::WrongPrevious => ApiError::new(
            ErrorCode::StaleHead,
            "The server has newer changes. The app will catch up and try again.",
        ),
        EntryError::NotAMember => ApiError::not_a_member(),
        EntryError::NotPermitted | EntryError::Hierarchy => ApiError::not_permitted(),
        EntryError::Invalid("banned") => ApiError::banned(),
        EntryError::Invalid("the invite is no longer valid") => ApiError::new(
            ErrorCode::EntryRefused,
            "This invite has expired. Ask for a new one.",
        ),
        EntryError::NotFound("invite") => ApiError::new(
            ErrorCode::NotFound,
            "This invite doesn't exist. Check the link, or ask for a new one.",
        ),
        other => ApiError::new(
            ErrorCode::EntryRefused,
            format!("The server refused this change: {other}."),
        ),
    }
}

fn head_of(c: &Community) -> pb::Head {
    pb::Head {
        root_hash: c.root_hash.to_vec(),
        sequence: c.head_sequence,
        hash: c.head_hash.to_vec(),
    }
}

impl CommunityService {
    /// Replays the stored log.
    pub async fn load(
        pool: PgPool,
        events: broadcast::Sender<Arc<pb::Event>>,
    ) -> Result<Self, ServerError> {
        let state = replay(&pool).await?;
        Ok(Self {
            pool,
            state: RwLock::new(state),
            events,
        })
    }

    pub async fn is_founded(&self) -> bool {
        self.state.read().await.is_some()
    }

    /// Makes a fresh one-time claim token, replacing any earlier one, and
    /// returns it. Whoever presents it may found the community.
    pub async fn new_claim_token(&self) -> Result<String, ServerError> {
        const ALPHABET: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
        // 32 characters from a 32-letter alphabet: 160 bits, uniform.
        let token: String = crate::random_bytes::<32>()
            .iter()
            .map(|b| ALPHABET[(b % 32) as usize] as char)
            .collect();
        db::set_setting(&self.pool, CLAIM_TOKEN, &Sha256::digest(token.as_bytes())).await?;
        Ok(token)
    }

    pub async fn head(&self) -> Option<pb::Head> {
        self.state.read().await.as_ref().map(head_of)
    }

    pub async fn is_member(&self, identity: &PublicKey) -> bool {
        self.state
            .read()
            .await
            .as_ref()
            .is_some_and(|c| c.is_member(identity))
    }

    pub async fn is_banned(&self, identity: &PublicKey) -> bool {
        self.state
            .read()
            .await
            .as_ref()
            .is_some_and(|c| c.bans.contains_key(identity))
    }

    /// What the log knows of a member's identity.
    pub async fn member_identity(&self, identity: &PublicKey) -> Option<KnownIdentity> {
        self.state
            .read()
            .await
            .as_ref()?
            .members
            .get(identity)
            .map(|m| m.identity.clone())
    }

    pub async fn preview_invite(
        &self,
        code_hash: &[u8],
        now: u64,
    ) -> Result<pb::InvitePreview, ApiError> {
        let guard = self.state.read().await;
        let c = guard.as_ref().ok_or_else(not_founded)?;
        valid_invite(c, code_hash, now)?;
        Ok(pb::InvitePreview {
            name: c.name.clone(),
            icon: c.icon.clone(),
            member_count: c.members.len() as u32,
            root_hash: c.root_hash.to_vec(),
        })
    }

    /// The use limit of a usable invite (0: unlimited).
    pub async fn invite_max_uses(&self, code_hash: &[u8], now: u64) -> Result<u32, ApiError> {
        let guard = self.state.read().await;
        let c = guard.as_ref().ok_or_else(not_founded)?;
        Ok(valid_invite(c, code_hash, now)?.max_uses)
    }

    /// Whether `token` is the current claim token. False once the
    /// community is founded, since founding deletes the token.
    pub async fn claim_token_matches(&self, token: &str) -> Result<bool, ServerError> {
        let stored = db::setting(&self.pool, CLAIM_TOKEN).await?;
        Ok(stored.is_some_and(|hash| {
            // Compare digests, so timing reveals nothing about the token.
            hash.as_slice() == Sha256::digest(token.as_bytes()).as_slice()
        }))
    }

    /// Entries after `after` (or from the founding entry), for members.
    pub async fn entries(
        &self,
        reader: &PublicKey,
        after: u64,
        from_start: bool,
        limit: u32,
    ) -> Result<pb::Entries, Failure> {
        let head = {
            let guard = self.state.read().await;
            let c = guard.as_ref().ok_or_else(not_founded)?;
            if !c.is_member(reader) {
                return Err(ApiError::not_a_member().into());
            }
            head_of(c)
        };
        let limit = match limit {
            0 => 100,
            n => n.min(MAX_ENTRIES_PER_PAGE),
        };
        let first: i64 = if from_start {
            0
        } else {
            after.saturating_add(1).min(i64::MAX as u64) as i64
        };
        let rows: Vec<Vec<u8>> = sqlx::query_scalar(
            "SELECT entry FROM governance_log WHERE sequence >= $1 ORDER BY sequence LIMIT $2",
        )
        .bind(first)
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(ServerError::from)?;
        let entries = rows
            .iter()
            .map(|b| Signed::decode(b.as_slice()).map_err(|e| ServerError::Corrupt(e.to_string())))
            .collect::<Result<_, _>>()?;
        Ok(pb::Entries {
            entries,
            head: Some(head),
        })
    }

    /// Checks an entry with the shared core and, if it replays, stores it.
    /// `author` is the signed-in identity, which must have signed it; `ip`
    /// is the client's address, for ban prefixes; `now` is Unix seconds.
    pub async fn submit(
        &self,
        author: &PublicKey,
        signed: &Signed,
        claim_token: &str,
        relay: Option<&pb::Relay>,
        ip: IpAddr,
        now: u64,
    ) -> Result<pb::EntryAccepted, Failure> {
        let (entry, signer) = community::open_entry(signed).map_err(|e| match e {
            EntryError::BadSignature => ApiError::new(
                ErrorCode::BadSignature,
                "This change's signature doesn't verify.",
            ),
            _ => ApiError::malformed(),
        })?;
        // An entry is the submitter's own, signed now, unless it is relayed:
        // one the community accepted before (a server restored from an old
        // backup, or one that withheld it), vouched for by a member.
        let own = signer == *author && entry.created_at.abs_diff(now) <= MAX_CLOCK_SKEW_SECONDS;
        // A relayed entry may be old, never from the future: every later
        // entry would be refused until its time.
        let from_future = entry.created_at > now.saturating_add(MAX_CLOCK_SKEW_SECONDS);
        if (!own && relay.is_none()) || from_future {
            return Err(if signer != *author && relay.is_none() {
                ApiError::new(
                    ErrorCode::NotPermitted,
                    "Changes must be signed by the identity you're signed in as.",
                )
            } else {
                ApiError::new(
                    ErrorCode::Clock,
                    "Your device's clock is more than 5 minutes off. Set it to update automatically, then try again.",
                )
            }
            .into());
        }
        let hash = community::entry_hash(signed);
        let accepted = pb::EntryAccepted {
            sequence: entry.sequence,
            hash: hash.to_vec(),
        };

        let mut guard = self.state.write().await;
        let Some(c) = guard.as_mut() else {
            return self.found(&mut guard, signed, claim_token, accepted).await;
        };
        if entry.sequence <= c.head_sequence {
            // A repeat of an entry already stored is accepted again, and not
            // announced again.
            let stored: Option<Vec<u8>> =
                sqlx::query_scalar("SELECT hash FROM governance_log WHERE sequence = $1")
                    .bind(entry.sequence as i64)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(ServerError::from)?;
            return match stored {
                Some(h) if h == hash => Ok(accepted),
                _ => Err(refused(&EntryError::WrongSequence {
                    expected: c.head_sequence + 1,
                })
                .into()),
            };
        }
        if let (true, Some(Change::Join(join))) = (own, &entry.change) {
            self.check_ban_prefix(c, join, ip).await?;
        }
        // Apply to a copy; the state moves only once the entry is stored.
        let mut next = c.clone();
        let applied = next.apply(signed).map_err(|e| Failure::from(refused(&e)))?;
        if !own {
            let relay = relay.expect("checked above");
            if !vouches(c, &next, relay, &applied) {
                return Err(ApiError::new(
                    ErrorCode::NotPermitted,
                    "This change isn't vouched for by a current member, so it can't be added for someone else.",
                )
                .into());
            }
        }
        match self.store_entry(signed, &applied, author, ip).await {
            Ok(()) => {
                *c = next;
                let event = pb::Event {
                    event: Some(pb::event::Event::EntryAppended(signed.clone())),
                };
                // Sent under the lock, so members receive entries in order.
                let _ = self.events.send(Arc::new(event));
                Ok(accepted)
            }
            Err(e) => {
                // The commit may have landed with its acknowledgement lost:
                // re-read the table if it can be read, else keep the old state.
                let Ok(state) = replay(&self.pool).await else {
                    return Err(e.into());
                };
                let landed = state.as_ref().is_some_and(|c| {
                    c.head_sequence == applied.sequence && c.head_hash == applied.hash
                });
                *guard = state;
                if landed {
                    let event = pb::Event {
                        event: Some(pb::event::Event::EntryAppended(signed.clone())),
                    };
                    let _ = self.events.send(Arc::new(event));
                    return Ok(accepted);
                }
                Err(e.into())
            }
        }
    }

    /// Stores an applied entry and what it implies (ban prefixes, the
    /// removed member's attestation, a joiner's network) in one transaction.
    async fn store_entry(
        &self,
        signed: &Signed,
        applied: &community::Applied,
        author: &PublicKey,
        ip: IpAddr,
    ) -> Result<(), ServerError> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("INSERT INTO governance_log (sequence, hash, entry) VALUES ($1, $2, $3)")
            .bind(applied.sequence as i64)
            .bind(applied.hash.as_slice())
            .bind(signed.encode_to_vec())
            .execute(&mut *tx)
            .await?;
        match &applied.effect {
            Effect::MemberRemoved { member, banned } => {
                let key = member.as_bytes().as_slice();
                if *banned {
                    sqlx::query(
                        "INSERT INTO ban_prefixes (prefix, ban_sequence, expires_at)
                         SELECT prefix, $2, now() + make_interval(days => $3)
                         FROM member_presence WHERE identity_key = $1 AND prefix IS NOT NULL",
                    )
                    .bind(key)
                    .bind(applied.sequence as i64)
                    .bind(BAN_PREFIX_DAYS)
                    .execute(&mut *tx)
                    .await?;
                }
                sqlx::query("DELETE FROM attestations WHERE signer = $1")
                    .bind(key)
                    .execute(&mut *tx)
                    .await?;
            }
            Effect::MemberJoined(member) if member == author => {
                record_presence(&mut tx, member, ip).await?;
            }
            _ => {}
        }
        tx.commit().await?;
        Ok(())
    }

    async fn found(
        &self,
        guard: &mut Option<Community>,
        signed: &Signed,
        claim_token: &str,
        accepted: pb::EntryAccepted,
    ) -> Result<pb::EntryAccepted, Failure> {
        let expected = db::setting(&self.pool, CLAIM_TOKEN)
            .await
            .map_err(ServerError::from)?;
        let presented: Vec<u8> = Sha256::digest(claim_token.as_bytes()).to_vec();
        if claim_token.is_empty() || expected.as_deref() != Some(presented.as_slice()) {
            return Err(ApiError::new(
                ErrorCode::NotPermitted,
                "This server hasn't been set up yet. Open the setup link from the server's install output.",
            )
            .into());
        }
        let (community, applied) =
            Community::found(signed).map_err(|e| Failure::from(refused(&e)))?;
        let mut tx = self.pool.begin().await.map_err(ServerError::from)?;
        sqlx::query("INSERT INTO governance_log (sequence, hash, entry) VALUES (0, $1, $2)")
            .bind(applied.hash.as_slice())
            .bind(signed.encode_to_vec())
            .execute(&mut *tx)
            .await
            .map_err(ServerError::from)?;
        sqlx::query("DELETE FROM server_settings WHERE name = $1")
            .bind(CLAIM_TOKEN)
            .execute(&mut *tx)
            .await
            .map_err(ServerError::from)?;
        tx.commit().await.map_err(ServerError::from)?;
        *guard = Some(community);
        let event = pb::Event {
            event: Some(pb::event::Event::EntryAppended(signed.clone())),
        };
        let _ = self.events.send(Arc::new(event));
        Ok(accepted)
    }

    /// A join from a network a ban extends to needs an invite created after
    /// that ban.
    async fn check_ban_prefix(
        &self,
        c: &Community,
        join: &pb::Join,
        ip: IpAddr,
    ) -> Result<(), Failure> {
        let newest_ban: Option<i64> = sqlx::query_scalar(
            "SELECT max(ban_sequence) FROM ban_prefixes WHERE prefix = $1 AND expires_at > now()",
        )
        .bind(prefix(ip))
        .fetch_one(&self.pool)
        .await
        .map_err(ServerError::from)?;
        let Some(ban) = newest_ban else { return Ok(()) };
        let invite_created = (!join.invite_code.is_empty())
            .then(|| {
                c.invites
                    .get(&community::invite_code_hash(&join.invite_code))
                    .map(|i| i.created)
            })
            .flatten();
        match invite_created {
            Some(created) if created as i64 > ban => Ok(()),
            _ => Err(ApiError::new(
                ErrorCode::Banned,
                "Someone on your network was banned from this server. Ask an admin for a new invite.",
            )
            .into()),
        }
    }

    /// Records where a member connects from, so a ban can extend to that
    /// network. Non-members leave no record.
    pub async fn seen(&self, identity: &PublicKey, ip: IpAddr) -> Result<(), ServerError> {
        if !self.is_member(identity).await {
            return Ok(());
        }
        let mut conn = self.pool.acquire().await?;
        record_presence(&mut conn, identity, ip).await
    }

    /// Keeps a member's latest attestation of a head this server holds.
    pub async fn attest(&self, signer: &PublicKey, signed: &Signed) -> Result<(), Failure> {
        // Held until the row is stored, so a removal (which deletes the
        // member's attestation) cannot land between the check and the insert.
        let guard = self.state.read().await;
        let attested = {
            let c = guard.as_ref().ok_or_else(not_founded)?;
            community::verify_attestation(c, signer, signed).map_err(|e| match e {
                EntryError::NotAMember => ApiError::not_a_member(),
                EntryError::BadSignature => ApiError::new(
                    ErrorCode::BadSignature,
                    "This attestation's signature doesn't verify.",
                ),
                _ => ApiError::malformed(),
            })?
        };
        let stored: Option<Vec<u8>> =
            sqlx::query_scalar("SELECT hash FROM governance_log WHERE sequence = $1")
                .bind(attested.head_sequence.min(i64::MAX as u64) as i64)
                .fetch_optional(&self.pool)
                .await
                .map_err(ServerError::from)?;
        if stored.as_deref() != Some(attested.head_hash.as_slice()) {
            return Err(ApiError::new(
                ErrorCode::StaleHead,
                "This server doesn't hold the changes your app has. The app will send them.",
            )
            .into());
        }
        sqlx::query(
            "INSERT INTO attestations (signer, head_sequence, created_at, attestation) VALUES ($1, $2, $3, $4)
             ON CONFLICT (signer) DO UPDATE SET head_sequence = EXCLUDED.head_sequence,
               created_at = EXCLUDED.created_at, attestation = EXCLUDED.attestation
             WHERE attestations.created_at < EXCLUDED.created_at",
        )
        .bind(signer.as_bytes().as_slice())
        .bind(attested.head_sequence as i64)
        .bind(attested.created_at.min(i64::MAX as u64) as i64)
        .bind(signed.encode_to_vec())
        .execute(&self.pool)
        .await
        .map_err(ServerError::from)?;
        let event = pb::AttestationEvent {
            signer: signer.to_vec(),
            attestation: Some(signed.clone()),
        };
        let _ = self.events.send(Arc::new(pb::Event {
            event: Some(pb::event::Event::Attestation(event)),
        }));
        drop(guard);
        Ok(())
    }

    /// Clears network prefixes and ban extensions older than 30 days.
    pub async fn expire(&self) -> Result<(), ServerError> {
        sqlx::query(
            "UPDATE member_presence SET prefix = NULL WHERE prefix IS NOT NULL AND last_seen < now() - interval '30 days'",
        )
        .execute(&self.pool)
        .await?;
        sqlx::query("DELETE FROM ban_prefixes WHERE expires_at <= now()")
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}

fn not_founded() -> ApiError {
    ApiError::new(ErrorCode::NotFound, "This server hasn't been set up yet.")
}

async fn record_presence(
    conn: &mut sqlx::PgConnection,
    identity: &PublicKey,
    ip: IpAddr,
) -> Result<(), ServerError> {
    sqlx::query(
        "INSERT INTO member_presence (identity_key, prefix, last_seen) VALUES ($1, $2, now())
         ON CONFLICT (identity_key) DO UPDATE SET prefix = EXCLUDED.prefix, last_seen = now()",
    )
    .bind(identity.as_bytes().as_slice())
    .bind(prefix(ip))
    .execute(conn)
    .await?;
    Ok(())
}

async fn replay(pool: &PgPool) -> Result<Option<Community>, ServerError> {
    let rows: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT entry FROM governance_log ORDER BY sequence")
            .fetch_all(pool)
            .await?;
    if rows.is_empty() {
        return Ok(None);
    }
    let entries = rows
        .iter()
        .map(|b| Signed::decode(b.as_slice()).map_err(|e| ServerError::Corrupt(e.to_string())))
        .collect::<Result<Vec<_>, _>>()?;
    Community::replay(&entries).map(Some).map_err(|(index, e)| {
        ServerError::Corrupt(format!("stored entry {index} does not replay: {e}"))
    })
}

/// Why a request failed: refused for the client's reasons, or broken on the
/// server's side.
#[derive(Debug)]
pub enum Failure {
    Refused(ApiError),
    Server(ServerError),
}

impl From<ApiError> for Failure {
    fn from(e: ApiError) -> Self {
        Failure::Refused(e)
    }
}

impl From<ServerError> for Failure {
    fn from(e: ServerError) -> Self {
        Failure::Server(e)
    }
}

/// Whether `relay` is a vouch for exactly the entry's sequence and hash by
/// a member both before and after it: so no joiner vouches for their own
/// (backdated) join, and a member the entry removes vouches for nothing.
/// An author may vouch for their own entry: after a restore from an old
/// backup, they may be the only one holding it.
fn vouches(
    before: &Community,
    after: &Community,
    relay: &pb::Relay,
    applied: &community::Applied,
) -> bool {
    let Ok(attester) = PublicKey::from_bytes(&relay.attester) else {
        return false;
    };
    let Some(attestation) = &relay.attestation else {
        return false;
    };
    before.is_member(&attester)
        && community::verify_vouch(after, &attester, attestation)
            .is_ok_and(|a| a.head_sequence == applied.sequence && a.head_hash == applied.hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prefix_is_the_ipv4_address_or_the_ipv6_slash_64() {
        assert_eq!(prefix("203.0.113.7".parse().unwrap()), "203.0.113.7/32");
        assert_eq!(
            prefix("2001:db8:aa:bb:1:2:3:4".parse().unwrap()),
            "2001:db8:aa:bb::/64"
        );
        assert_eq!(
            prefix("::ffff:203.0.113.7".parse().unwrap()),
            "203.0.113.7/32"
        );
    }
}
