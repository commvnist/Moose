//! What an entry made now, or given back, has to pass besides the replay.

use super::*;

impl Community {
    /// Checks an entry's moderation fields against their limits, and that
    /// a conversation's settings change only its name. These are judged
    /// only where an entry is made (the server taking a submission, an app
    /// before signing one): replay skips a moderation field that breaks
    /// them, as releases that predate the field do, and takes a
    /// conversation's other settings, as every release does, so every
    /// version agrees on which entries stand, whichever version stored
    /// them. A names key that breaks its rules is refused here alone for the
    /// same reason. Everything else about the entry is [`Community::apply`]'s.
    pub fn check_new(&self, signed: &Signed) -> Result<(), EntryError> {
        // Every field, those too that replay would pass over. A founding
        // entry, which is not checked here, may hold one.
        let entry =
            CommunityEntry::decode(signed.body.as_slice()).map_err(|_| EntryError::Malformed)?;
        if let Some(PbChange::EditChannel(c)) = &entry.change
            && c.signed_until.is_some()
        {
            return Err(EntryError::Invalid("no channel asks who sends"));
        }
        if let Some(PbChange::DeleteMessage(c)) = &entry.change
            && message_number(&c.message_id).is_none()
        {
            return Err(EntryError::Invalid("no message has this number"));
        }
        if matches!(
            entry.change,
            Some(
                PbChange::CreateWebhook(_)
                    | PbChange::RotateWebhook(_)
                    | PbChange::DeleteWebhook(_)
            )
        ) {
            return Err(EntryError::Invalid("there are no webhooks"));
        }
        self.check_settings(signed)?;
        self.check_step(signed)
    }

    /// Refuses a new entry whose names key replay would pass over.
    pub(super) fn check_step(&self, signed: &Signed) -> Result<(), EntryError> {
        let (entry, author) = open_entry(signed)?;
        let (Some(step), Some(change)) = (&entry.names_key, &entry.change) else {
            return Ok(());
        };
        let counts = self.is_member(&author)
            && self
                .with_change(&author, change, entry.created_at)?
                .take_step(&author, step, entry.created_at);
        if counts {
            Ok(())
        } else {
            Err(EntryError::Invalid(
                "a new names key comes from a member who stays one, with four older ones at most",
            ))
        }
    }

    pub(super) fn check_settings(&self, signed: &Signed) -> Result<(), EntryError> {
        let (entry, author) = open_entry(signed)?;
        match &entry.change {
            Some(PbChange::SetCommunity(c)) => {
                // A group's members may all hold Manage Server, to name
                // it, which must not let one of them have its messages
                // expire: whatever isn't its name is refused, a setting
                // added later too.
                if self.is_conversation() {
                    let naming = pb::SetCommunity {
                        name: c.name.clone(),
                        sealed_name: c.sealed_name.clone(),
                        names_key_id: c.names_key_id.clone(),
                        message_timer_seconds: c.message_timer_seconds,
                        ..Default::default()
                    };
                    if *c != naming {
                        return Err(EntryError::Invalid(
                            "only a community has settings besides its name and message timer",
                        ));
                    }
                }
                if let Some(seconds) = c.message_timer_seconds
                    && !self.sets_timer(&author, seconds)
                {
                    return Err(EntryError::Invalid(
                        if seconds == 0 || MESSAGE_TIMER.contains(&seconds) {
                            "only the group's owner sets how long messages stay"
                        } else {
                            "messages disappear after a day at the least, a year at the most"
                        },
                    ));
                }
                if c.verification_level.is_some_and(|l| level_of(l).is_none()) {
                    return Err(EntryError::Invalid("unknown verification level"));
                }
                if let Some(rules) = &c.automod {
                    self.check_automod(rules)?;
                }
                if let Some(to) = &c.offer_to {
                    if !self.acts_as_owner(&author) {
                        return Err(EntryError::Invalid(
                            "only the owner can hand over the community",
                        ));
                    }
                    if !to.is_empty() && !self.may_own(&key(to)?, entry.created_at) {
                        return Err(EntryError::Invalid(
                            "only a member who isn't a bot, timed out or disputed can own the community",
                        ));
                    }
                    if !self.offer_stands(&author, to, c.offer_order.as_ref(), entry.created_at) {
                        return Err(EntryError::Invalid(
                            "the owner's recovery key must sign the offer as it stands now",
                        ));
                    }
                    if self.offered_to == key(to).ok() {
                        return Err(EntryError::Invalid("the offer changes nothing"));
                    }
                }
            }
            Some(PbChange::CreateChannel(c)) if c.slowmode_seconds > MAX_SLOWMODE_SECONDS => {
                return Err(EntryError::Limit("slow mode"));
            }
            Some(PbChange::EditChannel(c))
                if c.slowmode_seconds.is_some_and(|s| s > MAX_SLOWMODE_SECONDS) =>
            {
                return Err(EntryError::Limit("slow mode"));
            }
            Some(PbChange::Timeout(c)) if c.approve => {
                let member = key(&c.member)?;
                if !self.approval_holds(&member, c.until, entry.created_at) {
                    return Err(EntryError::Invalid(
                        "only a member who isn't approved or timed out can be approved",
                    ));
                }
                check_text(&c.reason, 0, MAX_TOPIC, "reason")?;
            }
            Some(
                PbChange::Timeout(pb::Timeout { reason, .. })
                | PbChange::Kick(pb::Kick { reason, .. }),
            ) => {
                check_text(reason, 0, MAX_TOPIC, "reason")?;
            }
            _ => {}
        }
        self.check_timeout(&author, entry.created_at, entry.change.as_ref())?;
        Self::check_versions(entry.change.as_ref(), entry.created_at)?;
        self.check_standing(&author, &author, entry.change.as_ref())
    }

    /// Whether `member` is timed out at `time`; nobody holds the owner back.
    pub(super) fn held_back(&self, member: &PublicKey, time: u64) -> bool {
        !self.acts_as_owner(member)
            && self
                .members
                .get(member)
                .is_some_and(|m| m.timeout_until > time)
    }

    /// Whether a time-out running at `time` keeps `author` from `change`: a
    /// rule the replay doesn't know, as those of
    /// [`Community::check_standing`]. Whoever went timed out joins again
    /// only once it has ended. A member timed out makes no invite and uses no
    /// permission over the community, the owner excepted; what they may still
    /// sign is what any member may about themselves, and what keeps the log
    /// or its copies going.
    pub(super) fn check_timeout(
        &self,
        author: &PublicKey,
        time: u64,
        change: Option<&PbChange>,
    ) -> Result<(), EntryError> {
        if let Some(PbChange::Join(_)) = change {
            return if self
                .gone
                .get(author)
                .is_some_and(|g| g.timeout_until > time)
            {
                Err(EntryError::Invalid(
                    "a person timed out here joins again once the time-out ends",
                ))
            } else {
                Ok(())
            };
        }
        if !self.held_back(author, time) {
            return Ok(());
        }
        let theirs = match change {
            Some(
                PbChange::Leave(_)
                | PbChange::UpdateIdentity(_)
                | PbChange::RotateIdentity(_)
                | PbChange::ChangeRecovery(_)
                // Judged by the permissions in its channel.
                | PbChange::DeleteMessage(_),
            )
            | None => true,
            Some(PbChange::SetNickname(c)) => c.member == author.as_bytes(),
            Some(PbChange::RevokeInvite(c)) => Hash::try_from(c.code_hash.as_slice())
                .ok()
                .and_then(|hash| self.invites.get(&hash))
                .is_some_and(|invite| invite.creator == *author),
            _ => false,
        };
        if theirs {
            Ok(())
        } else {
            Err(EntryError::Invalid(
                "a member who is timed out can't do this until the time-out ends",
            ))
        }
    }

    /// Checks an entry made before and given back now (a server restored
    /// from a backup), as `voucher`, the member vouching for it, signs: its
    /// author must have been entitled to it by the rules of
    /// [`Community::check_new`] on who may let whom in, or `voucher`,
    /// another member, must be. So nobody gets past those rules by dating
    /// an entry back and vouching for it themselves, and a log written
    /// before them is still given back by someone who manages it.
    pub fn check_vouched(&self, signed: &Signed, voucher: &PublicKey) -> Result<(), EntryError> {
        let (entry, author) = open_entry(signed)?;
        let change = entry.change.as_ref();
        Self::check_versions(change, entry.created_at)?;
        self.check_timeout(&author, entry.created_at, change)
            .or_else(|e| {
                // Whoever may lift the time-out may let through what it holds
                // back.
                let lifts = *voucher != author
                    && !self.held_back(voucher, entry.created_at)
                    && self.require(voucher, Permissions::TIMEOUT_MEMBERS).is_ok()
                    && self.require_above(voucher, &author).is_ok();
                if lifts { Ok(()) } else { Err(e) }
            })?;
        self.check_standing(&author, &author, change).or_else(|e| {
            if *voucher == author {
                return Err(e);
            }
            // A change of identity key naming a key in use here was taken
            // only by a server from before that rule; the owner may give
            // back a log holding one.
            if matches!(change, Some(PbChange::RotateIdentity(_))) && self.acts_as_owner(voucher) {
                return Ok(());
            }
            // Seeing the channel isn't enough to let others in: whoever
            // vouches for that could have done it.
            if e == EntryError::OpensHiddenChannel
                && change.is_none_or(|c| self.with_change(voucher, c, self.head_time).is_err())
            {
                return Err(e);
            }
            self.check_standing(voucher, &author, change)
        })
    }

    /// Checks an entry another member made and `voucher` passes on, as a
    /// server judges it before it takes it. Limits on moderation settings
    /// bind entries made now; one passed on was taken by its rules when
    /// made, and replay skips what breaks them. Replay takes a
    /// conversation's settings, though, and an author may vouch for a
    /// backdated entry of their own, so there the rules of
    /// [`Community::check_new`] on settings apply too.
    pub fn check_relayed(&self, signed: &Signed, voucher: &PublicKey) -> Result<(), EntryError> {
        if self.is_conversation() {
            self.check_settings(signed)?;
        }
        self.check_vouched(signed, voucher)
    }

    /// Whether `who` may let people in as `author`'s `change` does (their
    /// own, or one `who` vouches for), by rules the replay doesn't know. They bind an entry where it is made (by the
    /// server taking it, and the app before signing it): an app or server
    /// from before a rule replays entries that break it, so refusing one
    /// in the replay would part it from those that hold it.
    ///
    /// Nobody comes in by the invite of someone banned, unless who decides on
    /// bans vouches for it. A change of identity key names no other member's
    /// key, or a banned one, unless the owner vouches: the replay keeps one
    /// signed by a replaced recovery key as a dispute, which would mark that
    /// key disputed and take its holder's powers. Moving a channel between
    /// categories, or setting it to follow its category, changes who can see it
    /// as setting its overwrites does, and needs the same: Manage Roles, a
    /// place above each role and member it touches, and what it changes held.
    /// Whatever changes who can see a channel lets nobody new into one that
    /// `who` can't see.
    pub(super) fn check_standing(
        &self,
        who: &PublicKey,
        author: &PublicKey,
        change: Option<&PbChange>,
    ) -> Result<(), EntryError> {
        match change {
            Some(PbChange::RotateIdentity(c)) => {
                let statement = c.statement.as_ref().ok_or(EntryError::Malformed)?;
                let named = pb::RotationStatement::decode(statement.body.as_slice())
                    .map_err(|_| EntryError::Malformed)?;
                let new = key(&named.new_identity_key)?;
                let Ok(subject) = self.member_with_key(&key(&named.old_identity_key)?) else {
                    return Ok(());
                };
                if new == subject {
                    return Ok(());
                }
                if self.members.contains_key(&new) || self.bans.contains_key(&new) {
                    return Err(EntryError::Invalid("the new key is already in use here"));
                }
                // A dispute marks the key it names disputed, which keeps its
                // holder from joining by any invite made before it: it names
                // no key a member, a bot or a rotation away (retired) ever
                // held here, and none disputed already.
                let Some(document) = c.new_document.as_ref() else {
                    return Ok(());
                };
                let Ok(seen) = identity::verify_document(document) else {
                    return Ok(());
                };
                let mut known = self.members[&subject].identity.clone();
                known.follow_recovery_changes(&seen);
                let disputes = matches!(
                    known.offer_rotation(statement),
                    Ok(identity::Change::Disputed)
                );
                if disputes
                    && (self.been_members.contains(&new) || self.disputed.contains_key(&new))
                {
                    return Err(EntryError::Invalid(
                        "a dispute names no key that was ever used here",
                    ));
                }
                Ok(())
            }
            Some(PbChange::Join(c)) => {
                let ended = invite_named(c)?
                    .and_then(|hash| self.invites.get(&hash))
                    .is_some_and(|invite| self.maker_out(invite));
                if ended
                    && !self
                        .base_permissions(who)
                        .contains(Permissions::BAN_MEMBERS)
                {
                    return Err(EntryError::Invalid("the invite is no longer valid"));
                }
                Ok(())
            }
            Some(change @ PbChange::EditChannel(c)) => {
                let Some(channel) = self.channels.get(&c.channel) else {
                    return Ok(());
                };
                let mut moved = channel.clone();
                if let Some(category) = c.category {
                    moved.category = (category != 0).then_some(category);
                }
                if let Some(synced) = c.synced_with_category {
                    moved.synced = synced;
                }
                let (before, after) = (self.overwrites_of(channel), self.overwrites_of(&moved));
                if before == after {
                    return Ok(());
                }
                self.may_set(who, before, after)?;
                self.check_hidden(who, author, change)
            }
            Some(
                change @ (PbChange::SetOverwrite(_)
                | PbChange::SetMemberRoles(_)
                | PbChange::EditRole(_)
                | PbChange::DeleteRole(_)),
            ) => self.check_hidden(who, author, change),
            _ => Ok(()),
        }
    }

    /// Refuses an identity document of a version after which there may be no
    /// next one ([`identity::version_leaps`]), in an entry made at `at`.
    pub(super) fn check_versions(change: Option<&PbChange>, at: u64) -> Result<(), EntryError> {
        // One that doesn't verify is the replay's to refuse.
        match document_in(change).map(identity::verify_document) {
            Some(Ok(d)) if identity::version_leaps(d.version, at) => Err(EntryError::VersionLeaps),
            _ => Ok(()),
        }
    }

    /// Whether `author` may make `change` next, at `time`, and isn't timed
    /// out.
    pub fn takes_from(&self, author: &PublicKey, change: &PbChange, time: u64) -> bool {
        self.with_change(author, change, time).is_ok()
            && self.check_timeout(author, time, Some(change)).is_ok()
    }

    /// This state after `change` by `author`, made next at `time`.
    pub(super) fn with_change(
        &self,
        author: &PublicKey,
        change: &PbChange,
        time: u64,
    ) -> Result<Self, EntryError> {
        let mut after = self.clone();
        let context = Context {
            author: *author,
            // Nobody signed it yet.
            device: *author,
            sequence: self.head_sequence + 1,
            time,
        };
        after.change(&context, change.clone())?;
        Ok(after)
    }

    /// Whether whoever made `invite` was removed or banned from this
    /// community since: it lets nobody in then. A group's invites name who
    /// they are for, whom its owner keeps out apart from who asked them in.
    pub fn maker_out(&self, invite: &Invite) -> bool {
        !self.is_conversation() && (invite.maker_removed || self.bans.contains_key(&invite.creator))
    }
}
