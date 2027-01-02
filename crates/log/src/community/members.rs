//! Who belongs here, with which devices, and who owns it.

use super::*;

impl Community {
    /// Whether `member` could own the community at `time`: a person here,
    /// not timed out.
    pub fn may_own(&self, member: &PublicKey, time: u64) -> bool {
        !self.is_conversation()
            && *member != self.owner
            && self
                .members
                .get(member)
                .is_some_and(|m| m.bot.is_none() && m.timeout_until <= time)
    }

    /// Whether `author`'s offer of the community at `time` stands: made by
    /// the owner, to someone who may own it, with `order` from the owner's
    /// recovery key, or taking an offer back.
    pub(super) fn offer_stands(
        &self,
        author: &PublicKey,
        to: &[u8],
        order: Option<&Signed>,
        time: u64,
    ) -> bool {
        self.acts_as_owner(author)
            && !self.is_conversation()
            && (to.is_empty()
                || key(to).is_ok_and(|to| {
                    self.may_own(&to, time) && order.is_some_and(|o| self.orders(o, &to, time))
                }))
    }

    /// Whether `order` is the owner's recovery key's to offer the community
    /// to `to` at `time`.
    pub(super) fn orders(&self, order: &Signed, to: &PublicKey, time: u64) -> bool {
        let owner = self.account(&self.owner);
        let recovery = owner.and_then(|owner| owner.way(WayKind::Recovery, time));
        recovery.is_some_and(|key| key.verify(Purpose::HandOver, order).is_ok())
            && order.body == self.hand_over(to).encode_to_vec()
    }

    pub(super) fn hand_over(&self, to: &PublicKey) -> pb::HandOver {
        pb::HandOver {
            root_hash: self.root_hash.to_vec(),
            from: self.owner.to_vec(),
            to: to.to_vec(),
            after: self.offer_changed,
        }
    }

    /// The owner's offer of the community to `to`, which their `recovery`
    /// key signs at `time`; `None` where it isn't the one that counts then.
    pub fn offer(
        &self,
        recovery: &RecoveryKey,
        to: &PublicKey,
        time: u64,
    ) -> Option<pb::SetCommunity> {
        let signing = recovery.signing_key();
        let account = self.account(&self.owner)?;
        (Some(signing.public()) == account.way(WayKind::Recovery, time)).then(|| pb::SetCommunity {
            offer_to: Some(to.to_vec()),
            offer_order: Some(signing.sign(Purpose::HandOver, self.hand_over(to).encode_to_vec())),
            ..Default::default()
        })
    }

    /// `who`, a member here, owns the community from `time` on.
    pub(super) fn owner_is(&mut self, who: &PublicKey, time: u64) {
        self.owner = *who;
        self.offered_to = None;
        self.taken_over_at = Some(time);
        // As its founder: handing it on later holds nobody back as a new
        // member.
        self.members.get_mut(who).expect("checked").approved = true;
    }

    pub(super) fn removed_by_others(&mut self, who: &PublicKey, sequence: u64) {
        if let Some(gone) = self.gone.get_mut(who) {
            gone.removed_at = sequence;
        }
    }

    /// Takes `who` out of the members at `time`, noting what outlasts it.
    pub(super) fn remove_member(&mut self, who: &PublicKey, time: u64) -> Option<Member> {
        let member = self.members.remove(who)?;
        self.relist(who, Some(&member.account));
        self.names_key_due = true;
        if self.offered_to == Some(*who) {
            self.offered_to = None;
        }
        self.gone.insert(
            *who,
            Gone {
                until: time,
                timeout_until: member.timeout_until,
                account: member.account.clone(),
                removed_at: 0,
            },
        );
        Some(member)
    }

    /// Whether the log shows `device` as `account`'s when a message the
    /// server dates `at` was sent: their chain lists it, or it was taken off
    /// no earlier than `at`, and somebody gone went no earlier than that, give
    /// or take what clocks may differ by. Whoever got a new device keeps what
    /// they wrote with the old one. That what a device sent later isn't dated
    /// back, the server is trusted with.
    pub fn sender_known(&self, account: &PublicKey, device: &PublicKey, at: u64) -> bool {
        if let Some(member) = self.members.get(account) {
            return member.account.had_device(device, at);
        }
        self.gone.get(account).is_some_and(|gone| {
            gone.account.had_device(device, at)
                && at <= gone.until.saturating_add(CLOCKS_DIFFER_SECONDS)
        })
    }

    /// Ownership of a conversation its owner left passes to the member who
    /// joined first; with nobody left, the space is empty and awaits
    /// deletion.
    pub(super) fn pass_ownership(&mut self) {
        if let Some((&next, _)) = self.members.iter().min_by_key(|(_, m)| m.joined_sequence) {
            self.owner = next;
        }
    }

    /// What this record knows of who `who` is, whether they are a member or
    /// were one.
    pub fn behind(&self, who: &PublicKey) -> Option<&Behind> {
        let member = self.members.get(who).map(|m| &m.account);
        member.or_else(|| self.gone.get(who).map(|gone| &gone.account))
    }

    /// The same of their account, which a mask doesn't name.
    pub fn account(&self, who: &PublicKey) -> Option<&Arc<AccountState>> {
        self.behind(who)?.known()
    }

    /// Refuses an account that lists a device of another member.
    pub(super) fn check_devices(&self, account: &Behind) -> Result<(), EntryError> {
        let theirs = |device| match self.listed.get(device) {
            Some(who) => who == account.id(),
            None => true,
        };
        match account.devices().all(theirs) {
            true => Ok(()),
            false => Err(EntryError::Invalid("another member has this device")),
        }
    }

    /// Notes `who`'s devices as they are now, where they were those of `was`.
    pub(super) fn relist(&mut self, who: &PublicKey, was: Option<&Behind>) {
        let listed = Arc::make_mut(&mut self.listed);
        for device in was.iter().flat_map(|was| was.devices()) {
            listed.remove(device);
        }
        if let Some(member) = self.members.get(who) {
            listed.extend(member.account.devices().map(|device| (*device, *who)));
        }
    }

    /// The account as an entry by `author` at `at` leaves it, where that brings
    /// steps of one: the joiner's, or a member's in [`PbChange::Account`]; or
    /// the author's mask, where the members go by masks. Who was here before
    /// comes back by nothing older than is known of them, so no device taken
    /// off meanwhile brings them.
    pub(super) fn brings(
        &self,
        author: &PublicKey,
        change: &PbChange,
        at: u64,
    ) -> Result<Option<Behind>, EntryError> {
        self.check_masks(change)?;
        if self.masks.is_some() {
            return self.brings_mask(author, change, at);
        }
        match change {
            PbChange::Join(c) => {
                if c.steps.is_empty() {
                    return Err(EntryError::Malformed);
                }
                let account = brought(author, self.account(author), &c.steps, at)?;
                let account = Behind::Account(account);
                self.check_devices(&account)?;
                Ok(Some(account))
            }
            PbChange::Account(c) => {
                let who = key(&c.account)?;
                let member = self.members.get(&who);
                let held = member.and_then(|member| member.account.known());
                let held = held.ok_or(EntryError::NotFound("member"))?;
                let account = brought(&who, Some(held), &c.steps, at)?;
                if Arc::ptr_eq(held, &account) {
                    return Err(EntryError::Invalid("the steps are known"));
                }
                let account = Behind::Account(account);
                self.check_devices(&account)?;
                Ok(Some(account))
            }
            _ => Ok(None),
        }
    }

    /// Refuses an entry whose device isn't its author's: by their account as
    /// the record knows it, or as the entry itself leaves it where it brings
    /// their own steps. So a device that an entry takes off doesn't sign it.
    /// Returns what the entry brings ([`Self::brings`]).
    pub(super) fn check_signer(
        &self,
        entry: &CommunityEntry,
        author: &PublicKey,
    ) -> Result<Option<Behind>, EntryError> {
        let device = key(&entry.device)?;
        let change = entry.change.as_ref().ok_or(EntryError::Malformed)?;
        // Whoever neither is a member nor asks to be one is told that first.
        if !matches!(change, PbChange::Join(_)) {
            self.require_member(author)?;
        }
        let brings = self.brings(author, change, entry.created_at)?;
        if self.masks.is_some() {
            self.check_mask_signer(entry, author, brings.as_ref())?;
            return Ok(brings);
        }
        approved_by(entry, None)?;
        let listed = match &brings {
            Some(account) if account.id() == author => account.lists(&device),
            _ => self.lists_device(author, &device),
        };
        match listed {
            true => Ok(brings),
            false => Err(EntryError::UnlistedDevice),
        }
    }

    /// Whether `device` is `who`'s or was before it left their account, by what
    /// this record knows: who wrote something back then.
    pub fn ever_listed(&self, who: &PublicKey, device: &PublicKey) -> bool {
        let behind = self.behind(who);
        behind.is_some_and(|b| b.lists(device) || b.was_device(device))
    }

    /// Whether `member`'s account, as this record knows it now, lists
    /// `device`: whether what it signs is theirs.
    pub fn lists_device(&self, member: &PublicKey, device: &PublicKey) -> bool {
        let known = self.members.get(member);
        known.is_some_and(|m| m.account.lists(device))
    }

    /// Whether `device` is one of `who`'s by what this record knows, where
    /// another one holds `there` of their account: a server that went back to
    /// before they took it off lists it again. One that this record doesn't
    /// know counts where the account there goes on from the one here.
    pub(super) fn takes_device(
        &self,
        who: &PublicKey,
        device: &PublicKey,
        there: Option<&Behind>,
    ) -> bool {
        let Some(known) = self.behind(who) else {
            return true;
        };
        known.lists(device)
            || there.is_some_and(|there| there.lists(device) && known.goes_on(there))
    }

    /// Whether `signed`, were it the next entry, is by a device of the author it
    /// names, whatever else there is to say of it. One that isn't is made up,
    /// by anybody at all.
    pub fn is_by_its_author(&self, signed: &Signed) -> bool {
        open_entry(signed).is_ok_and(|(entry, author)| self.check_signer(&entry, &author).is_ok())
    }
}
