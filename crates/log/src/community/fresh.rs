//! What an entry made now, or given back, has to pass besides the replay.

use super::*;

pub(super) const ONLY_NAMES: &str =
    "only a community has settings besides its name and message timer";

/// Whether `c` sets nothing but what a conversation has too.
pub(super) fn only_names(c: &pb::SetCommunity) -> bool {
    let naming = pb::SetCommunity {
        name: c.name.clone(),
        sealed_name: c.sealed_name.clone(),
        names_key_id: c.names_key_id.clone(),
        message_timer_seconds: c.message_timer_seconds,
        ..Default::default()
    };
    *c == naming
}

const NOT_SEALED: EntryError =
    EntryError::Invalid("a person's name is sealed, so that members alone read it");

/// A person's sealed name is there, and of the one size they all have.
fn check_own_name(sealed: &[u8]) -> Result<(), EntryError> {
    if sealed.len() == SEALED_OWN_NAME {
        Ok(())
    } else {
        Err(NOT_SEALED)
    }
}

impl Community {
    /// Checks an entry's moderation fields against their limits, and that
    /// a conversation's settings change only its name. These are judged
    /// only where an entry is made (the server taking a submission, an app
    /// before signing one): replay skips a moderation field that breaks
    /// them, as releases that predate the field do, and takes a
    /// conversation's other settings, as every release does, so every
    /// version agrees on which entries stand, whichever version stored
    /// them. A names key that breaks its rules is refused here alone for the
    /// same reason. So is a name of a person or a rule of automod that isn't
    /// sealed. Everything else about the entry is [`Community::apply`]'s.
    pub fn check_new(&self, signed: &Signed) -> Result<(), EntryError> {
        self.check_meant(signed)?;
        let (entry, _) = open_entry(signed)?;
        match &entry.change {
            // A mask's proof holds the name, and the replay takes none beside it.
            Some(PbChange::Join(_)) if self.masks.is_some() => Ok(()),
            Some(PbChange::Join(c)) => check_own_name(&c.sealed_name),
            Some(PbChange::SetNickname(c)) => {
                if c.nickname != PLACEHOLDER && c.nickname != OTHER_PLACEHOLDER {
                    return Err(NOT_SEALED);
                }
                check_own_name(&c.sealed_nickname)
            }
            Some(PbChange::SetCommunity(c)) if c.automod.is_some() => Err(EntryError::Invalid(
                "automod's rules are sealed, so that members alone read them",
            )),
            _ => Ok(()),
        }
    }

    /// Checks a founding entry made now, besides [`Community::found`]: its
    /// author's name is sealed. Who founds by a mask has it in the proof.
    pub fn check_founding(signed: &Signed) -> Result<(), EntryError> {
        match open_entry(signed)?.0.change {
            Some(PbChange::Found(c)) if !c.root.is_empty() => Ok(()),
            Some(PbChange::Found(c)) => check_own_name(&c.sealed_own_name),
            _ => Err(EntryError::NotFounding),
        }
    }

    /// [`Community::check_new`] of what an app is about to seal: names and
    /// rules are still as their member wrote them.
    pub fn check_meant(&self, signed: &Signed) -> Result<(), EntryError> {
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
                if self.is_conversation() && !only_names(c) {
                    return Err(EntryError::Invalid(ONLY_NAMES));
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
                            "only a member who isn't a bot or timed out can own the community",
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
                | PbChange::Account(_)
                | PbChange::MaskDevices(_)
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
    /// bans vouches for it. Moving a channel between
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

    /// Whether `author` may make `change` next, at `time`, and isn't timed
    /// out. Whether it takes their second signature, [`Self::needs_second`]
    /// says.
    pub fn takes_from(&self, author: &PublicKey, change: &PbChange, time: u64) -> bool {
        self.with_change(author, change, time).is_ok()
            && self.check_timeout(author, time, Some(change)).is_ok()
    }

    /// This state after `change` by `author`, made next at `time`, whatever
    /// signatures it takes.
    pub(super) fn with_change(
        &self,
        author: &PublicKey,
        change: &PbChange,
        time: u64,
    ) -> Result<Self, EntryError> {
        let mut after = self.clone();
        after.make(author, change, time)?;
        Ok(after)
    }

    /// Makes `change` as [`Self::with_change`] says, here.
    pub(super) fn make(
        &mut self,
        author: &PublicKey,
        change: &PbChange,
        time: u64,
    ) -> Result<(), EntryError> {
        let context = Context {
            author: *author,
            // Nobody signed it yet.
            device: *author,
            sequence: self.head_sequence + 1,
            time,
            approver: None,
            brings: self.brings(author, change, time)?,
        };
        self.change(&context, change.clone())?;
        Ok(())
    }

    /// Whether the time of `invite` is over at `now`. Among masks it works through
    /// the whole day that it names.
    pub fn is_late(&self, invite: &Invite, now: u64) -> bool {
        invite.expires_at != 0 && self.by_day(now) > invite.expires_at
    }

    /// Whether whoever made `invite` was removed or banned from this
    /// community since: it lets nobody in then. A group's invites name who
    /// they are for, whom its owner keeps out apart from who asked them in; but
    /// not where the members go by masks, and there the replay refuses it too.
    pub fn maker_out(&self, invite: &Invite) -> bool {
        (self.masks.is_some() || !self.is_conversation())
            && (invite.maker_removed || self.bans.contains_key(&invite.creator))
    }
}
