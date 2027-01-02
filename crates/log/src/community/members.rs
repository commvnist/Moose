//! Who belongs here, with which devices, and who owns it.

use super::*;

impl Community {
    /// Whether `member` could own the community at `time`: a person here,
    /// not timed out, whose key was never disputed (one invited again after
    /// a dispute would hold the owner's place without its powers).
    pub fn may_own(&self, member: &PublicKey, time: u64) -> bool {
        !self.is_conversation()
            && *member != self.owner
            && !self.disputed.contains_key(member)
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
                    self.may_own(&to, time) && order.is_some_and(|o| self.orders(o, &to))
                }))
    }

    /// Whether `order` is the owner's recovery key's to offer the community
    /// to `to` now.
    pub(super) fn orders(&self, order: &Signed, to: &PublicKey) -> bool {
        let recovery = self.members[&self.owner].identity.recovery();
        recovery.sign_key.verify(Purpose::HandOver, order).is_ok()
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
    /// key signs; `None` where it isn't the one the log knows them by.
    pub fn offer(&self, recovery: &RecoveryKey, to: &PublicKey) -> Option<pb::SetCommunity> {
        let signing = recovery.signing_key();
        let known = self.members.get(&self.owner)?.identity.recovery();
        (signing.public() == known.sign_key).then(|| pb::SetCommunity {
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
        self.names_key_due = true;
        if self.offered_to == Some(*who) {
            self.offered_to = None;
        }
        let document = member.identity.document();
        let listed = document.devices.iter().map(|d| d.device_key);
        self.gone.insert(
            *who,
            Gone {
                until: time,
                timeout_until: member.timeout_until,
                devices: listed.filter(|d| document.device(d).is_ok()).collect(),
                removed_at: 0,
            },
        );
        Some(member)
    }

    /// Whether the log shows `device` as `identity`'s when a message the
    /// server dates `at` was sent: a member's document lists it unrevoked,
    /// so a device its owner revoked (lost or stolen) speaks for them no
    /// more, or that of someone gone did, and they went no earlier than
    /// `at`, give or take what clocks may differ by.
    pub fn sender_known(&self, identity: &PublicKey, device: &PublicKey, at: u64) -> bool {
        if let Some(member) = self.members.get(identity) {
            return member.identity.document().device(device).is_ok();
        }
        self.gone.get(identity).is_some_and(|gone| {
            gone.devices.contains(device) && at <= gone.until.saturating_add(CLOCKS_DIFFER_SECONDS)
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

    /// Moves a member, their roles, overwrites, ownership and the invites
    /// they created from an old identity key to a new one, and retires the
    /// old key.
    pub(super) fn rekey(
        &mut self,
        old: PublicKey,
        new: PublicKey,
        known: KnownIdentity,
        time: u64,
    ) {
        self.retired.insert(old);
        self.renamed.note(old, new);
        if let Some(mut member) = self.remove_member(&old, time) {
            member.identity = known;
            self.been_members.insert(new);
            self.members.insert(new, member);
        }
        if self.owner == old {
            self.owner = new;
            // The offer names the old key.
            self.offered_to = None;
        }
        let (old_subject, new_subject) = (Subject::Member(old), Subject::Member(new));
        let move_overwrite = |overwrites: &mut BTreeMap<Subject, Overwrite>| {
            if let Some(o) = overwrites.remove(&old_subject) {
                overwrites.insert(new_subject, o);
            }
        };
        self.channels
            .values_mut()
            .for_each(|c| move_overwrite(&mut c.overwrites));
        self.categories
            .values_mut()
            .for_each(|c| move_overwrite(&mut c.overwrites));
        for invite in self.invites.values_mut().filter(|i| i.creator == old) {
            invite.creator = new;
        }
    }

    /// The member here who goes by `holder` since `changes` of their keys,
    /// which this record doesn't hold: each signed by the recovery key that
    /// was theirs then, as [`RotateIdentity`](pb::RotateIdentity) entries are,
    /// and the last to `holder`. Changes from before this record are passed
    /// over.
    pub fn member_behind(
        &self,
        holder: &PublicKey,
        changes: &[pb::RotateIdentity],
    ) -> Option<PublicKey> {
        let since = changes.iter().enumerate().find_map(|(at, change)| {
            let old = key_replaced(change)?;
            self.is_member(&old).then_some((at, old))
        });
        let (at, member) = since?;
        let mut known = self.members[&member].identity.clone();
        let mut now = member;
        for change in &changes[at..] {
            let document = identity::verify_document(change.new_document.as_ref()?).ok()?;
            known.follow_recovery_changes(&document);
            match known.offer_rotation(change.statement.as_ref()?).ok()? {
                identity::Change::Rotated { old, new } if old == now => now = new,
                _ => return None,
            }
        }
        let used = self.members.contains_key(&now)
            || self.bans.contains_key(&now)
            || self.disputed.contains_key(&now)
            || self.retired.contains(&now);
        (now == *holder && !used).then_some(member)
    }

    /// The member whose identity has, or once had, this key. Statements
    /// name the key they act on, so finding their subject needs no
    /// signature checks; the subject's own rules then verify the statement.
    pub fn member_with_key(&self, identity_key: &PublicKey) -> Result<PublicKey, EntryError> {
        if self.members.contains_key(identity_key) {
            return Ok(*identity_key);
        }
        self.members
            .iter()
            .find(|(_, m)| m.identity.key_history().contains(identity_key))
            .map(|(k, _)| *k)
            .ok_or(EntryError::NotFound("member"))
    }

    /// A disputed identity loses its roles and membership, deterministically
    /// on every replay; its keys may join again only by an invite created
    /// after this point. A disputed owner keeps the owner's place, so the
    /// community still has one, but loses its roles and every owner power
    /// ([`Community::acts_as_owner`]); clients show the dispute from the
    /// stored identity.
    pub(super) fn remove_disputed(
        &mut self,
        member: PublicKey,
        known: KnownIdentity,
        cx: &Context,
    ) -> Effect {
        for key in known.key_history() {
            self.disputed.insert(key, cx.sequence);
        }
        if member == self.owner {
            let m = self
                .members
                .get_mut(&member)
                .expect("the owner is a member");
            m.roles.clear();
            m.identity = known;
            self.offered_to = None;
            self.names_key_due = true;
        } else {
            self.remove_member(&member, cx.time);
        }
        Effect::IdentityDisputed(member)
    }

    pub(super) fn note_listings(&mut self, member: &PublicKey, sequence: u64) {
        for device in self.listed_devices(member) {
            if !self.listings.contains_key(&(device, *member)) {
                Arc::make_mut(&mut self.listings).insert((device, *member), sequence);
            }
        }
    }

    /// Whether `one` listed `device` before `other` did: of members who list
    /// one device, it is held for the first, also when they were out since.
    /// That can be the wrong one. A document lists devices without their say,
    /// and the log doesn't show whose one is: only its key packages do, which
    /// a server asks before it takes an entry (`check_listing`), and apps
    /// can't, as each may see others. That all apps agree counts more: those
    /// that hold different readers refuse each other's changes to a group,
    /// which stops everyone there, not one device. The one it is kept from
    /// has it once the other is out.
    pub(crate) fn lists_before(&self, device: PublicKey, one: PublicKey, other: PublicKey) -> bool {
        let since = |who| self.listings.get(&(device, who)).copied();
        (since(one).unwrap_or(u64::MAX), one) < (since(other).unwrap_or(u64::MAX), other)
    }

    /// The devices `member`'s document lists, without those it revokes.
    pub(super) fn listed_devices(&self, member: &PublicKey) -> BTreeSet<PublicKey> {
        let Some(m) = self.members.get(member) else {
            return BTreeSet::new();
        };
        let document = m.identity.document();
        let listed = document.devices.iter().map(|d| d.device_key);
        listed.filter(|d| !document.revoked.contains(d)).collect()
    }

    /// Refuses an entry whose device isn't its author's where the entry stands:
    /// by the author's identity document as the record knows it, or as the
    /// entry itself brings it where that lists the device first (joining, a
    /// new device, a new key). Never one that the record shows revoked. The
    /// document an entry brings is verified with the change it belongs to, and
    /// an entry whose document doesn't hold is refused there.
    pub(super) fn check_signer(
        &self,
        entry: &CommunityEntry,
        author: &PublicKey,
    ) -> Result<(), EntryError> {
        let device = key(&entry.device)?;
        if self.lists_device(author, &device) {
            return Ok(());
        }
        let member = self.members.get(author);
        let revoked = member.is_some_and(|m| m.identity.document().revoked.contains(&device));
        let brought = document_in(entry.change.as_ref());
        if !revoked && brought.is_some_and(|d| identity::says_it_lists(d, author, &device)) {
            return Ok(());
        }
        // Whoever neither is a member nor asks to be one is told that first.
        if member.is_none() && !matches!(entry.change, Some(PbChange::Join(_))) {
            return Err(EntryError::NotAMember);
        }
        Err(EntryError::UnlistedDevice)
    }

    /// Whether `member`'s identity document, as this record knows it now, lists
    /// `device` and doesn't revoke it: whether what it signs is theirs.
    pub fn lists_device(&self, member: &PublicKey, device: &PublicKey) -> bool {
        let known = self.members.get(member);
        known.is_some_and(|m| m.identity.document().device(device).is_ok())
    }

    pub(super) fn revoked_count(&self, member: &PublicKey) -> usize {
        self.members
            .get(member)
            .map_or(0, |m| m.identity.document().revoked.len())
    }

    /// For an `UpdateIdentity`, its subject, how many devices the log holds
    /// revoked for it before the change, and those it lists.
    pub(super) fn devices_before(
        &self,
        change: &PbChange,
    ) -> Option<(PublicKey, usize, BTreeSet<PublicKey>)> {
        let PbChange::UpdateIdentity(c) = change else {
            return None;
        };
        let subject = identity::verify_document(c.document.as_ref()?)
            .ok()?
            .identity_key;
        let listed = self.listed_devices(&subject);
        Some((subject, self.revoked_count(&subject), listed))
    }

    /// Whether `signed`, were it the next entry, is by a device of the author it
    /// names, whatever else there is to say of it. One that isn't is made up,
    /// by anybody at all.
    pub fn is_by_its_author(&self, signed: &Signed) -> bool {
        open_entry(signed).is_ok_and(|(entry, author)| self.check_signer(&entry, &author).is_ok())
    }
}
