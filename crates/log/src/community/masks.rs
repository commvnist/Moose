//! Masks: what stands for a person in a conversation, in place of their
//! account.
//!
//! | | |
//! |---|---|
//! | Mask | the first root's public key, made for this conversation alone |
//! | Root | the key that approves which keys are listed for the mask; any device of the person holds it |
//! | Key | each device's own, for this conversation alone |
//!
//! The server and the members judge all of this by the log, without learning
//! whose mask it is: that is in the sealed proof beside each key, which only
//! the members open ([`moose_identity::proof`]).
//!
//! | What an entry does | Who signs | Approved by |
//! |---|---|---|
//! | comes in with a mask (`Found`, `Join`) | a key it lists | its root |
//! | lists more keys, brings another root | a key that is listed, or that it lists | the root before |
//! | takes other keys off, which needs another root | the same, but none that it takes off | the root before |
//! | takes off its own key and does nothing else | that key | the root |
//! | anything else | a listed key | nobody |
//!
//! No key, root or mask comes a second time in one conversation, in whatever
//! place. So a key that was taken off stays off, nobody goes back to a root
//! that a lost device knows, and a mask that left doesn't come back: whoever
//! returns has another.
//!
//! An entry holds the hash of the one before it, and with an approval that of the
//! founding entry, so none stands in another conversation or at another place.
//!
//! What gives power takes no password here ([`crate::permissions::gives_power`]
//! isn't asked): a password's key would name the account. That holds for a log
//! whose founding entry brings a mask, which no community's may, and nothing
//! after the founding changes it.
//!
//! What somebody is called here is in the proof alone.
//!
//! An entry is dated to the day it was made on, or to that of the one before if
//! that is later ([`Community::dated`]): to the second, one look at the stored
//! logs would show which masks changed together, and with which account. So of
//! two things on one day only their order in one log is known.
//!
//! Everybody may invite here, and an invite can't say whom it is for. So each
//! lets one in and has an end, and none outlasts its maker: it ends when they
//! go, and when their mask gets another root, as a lost device may have made it.

use moose_identity::proof::{DAY, day_of};

use super::*;

/// The most keys a mask lists at a time: one for each device an account has.
pub const MAX_MASK_KEYS: usize = moose_identity::chain::MAX_DEVICES;

/// How long an invite among masks works at most, from the day it is made on.
pub const INVITE_LASTS: u64 = 31 * DAY;

/// Whether an entry dated `at` was made now, by a clock that is off by `slack`
/// at most. `masks`: in a conversation whose members go by masks.
pub fn is_of_now(masks: bool, at: u64, now: u64, slack: u64) -> bool {
    let earliest = now.saturating_sub(slack);
    let earliest = if masks { day_of(earliest) } else { earliest };
    (earliest..=now.saturating_add(slack)).contains(&at)
}

/// A key that a mask lists or did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaskKey {
    /// The root that approved it: the proof names it.
    pub root: PublicKey,
    /// The day the entry is dated to.
    pub added_at: u64,
    /// A [`pb::MaskProof`], sealed for the members.
    pub sealed_proof: Vec<u8>,
}

/// A mask as the log knows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mask {
    /// Every root it had, the one that counts last. The first is the mask's id.
    roots: Vec<PublicKey>,
    keys: BTreeMap<PublicKey, MaskKey>,
    /// Keys that were taken off, and when.
    gone: BTreeMap<PublicKey, u64>,
    /// The key it came in with, whether it is listed still or not: whose the
    /// mask is, that one's proof says for good.
    first: (PublicKey, MaskKey),
}

/// What a conversation of masks holds besides its members.
#[derive(Clone, Debug)]
pub(super) struct Masks {
    /// The mask that founded it: what a consent and a proof name the
    /// conversation by.
    space: PublicKey,
    /// Every mask, root and key that was ever here.
    used: BTreeSet<PublicKey>,
}

/// Who stands behind a member: an account, or the mask of one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Behind {
    Account(Arc<AccountState>),
    Mask(Arc<Mask>),
}

fn consent_body(space: &PublicKey, mask: &PublicKey) -> Vec<u8> {
    [space.as_bytes().as_slice(), mask.as_bytes()].concat()
}

/// The signature of `key` that `mask` may list it, in the conversation that
/// the mask `space` founded.
pub fn mask_consent(space: &PublicKey, mask: &PublicKey, key: &SigningKey) -> Vec<u8> {
    key.sign(Purpose::MaskConsent, consent_body(space, mask))
        .signature
}

/// Checks that an entry is approved by `root`, or by nobody where there is
/// none, for the conversation whose founding entry has the hash `of`, which that
/// entry itself can't name. That the approver has signed, [`open_entry`] saw.
pub(super) fn approved_by(
    entry: &CommunityEntry,
    root: Option<&PublicKey>,
    of: Option<&Hash>,
) -> Result<(), EntryError> {
    let Some(root) = root else {
        return match entry.approver.is_empty() {
            true => Ok(()),
            false => Err(EntryError::NotAWay),
        };
    };
    if entry.approver.is_empty() {
        return Err(EntryError::NeedsSecond);
    }
    if entry.approver != root.as_bytes() {
        return Err(EntryError::NotAWay);
    }
    match entry.root_hash == of.map_or(&[][..], |hash| &hash[..]) {
        true => Ok(()),
        false => Err(EntryError::Invalid(
            "the second signature is for another conversation",
        )),
    }
}

impl Masks {
    /// A key that was never here in any place, nor in `new`, which it joins.
    fn unused(&self, bytes: &[u8], new: &mut BTreeSet<PublicKey>) -> Result<PublicKey, EntryError> {
        let key = key(bytes)?;
        match !self.used.contains(&key) && new.insert(key) {
            true => Ok(key),
            false => Err(EntryError::Invalid("this key was here before")),
        }
    }

    /// The keys that `add` lists for `mask`, approved by `root`, in its order.
    fn listed(
        &self,
        mask: &PublicKey,
        root: &PublicKey,
        add: &[pb::MaskDevice],
        new: &mut BTreeSet<PublicKey>,
        at: u64,
    ) -> Result<Vec<(PublicKey, MaskKey)>, EntryError> {
        if add.len() > MAX_MASK_KEYS {
            return Err(EntryError::Limit("devices"));
        }
        let listed = add.iter().map(|add| {
            let key = self.unused(&add.key, new)?;
            if !names::is_sealed_proof(add.sealed_proof.len()) {
                return Err(EntryError::Invalid("no sealed proof has this length"));
            }
            let consent = Signed {
                body: consent_body(&self.space, mask),
                signature: add.consent.clone(),
                second: Vec::new(),
            };
            key.verify(Purpose::MaskConsent, &consent)
                .map_err(|_| EntryError::Invalid("the key doesn't agree to be listed"))?;
            let listed = MaskKey {
                root: *root,
                added_at: at,
                sealed_proof: add.sealed_proof.clone(),
            };
            Ok((key, listed))
        });
        listed.collect()
    }

    /// The mask that `mask` comes in with, by its root and the keys it lists.
    fn comes_in(
        &self,
        mask: &PublicKey,
        root: &[u8],
        devices: &[pb::MaskDevice],
        at: u64,
    ) -> Result<Mask, EntryError> {
        let mut new = BTreeSet::new();
        let root = self.unused(root, &mut new)?;
        if root != *mask {
            return Err(EntryError::Invalid("a mask is called by its first root"));
        }
        let listed = self.listed(mask, &root, devices, &mut new, at)?;
        let first = listed.first().ok_or(EntryError::Malformed)?.clone();
        Ok(Mask {
            roots: vec![root],
            keys: listed.into_iter().collect(),
            gone: BTreeMap::new(),
            first,
        })
    }

    /// `mask` after `change`.
    fn changed(&self, mask: &Mask, change: &pb::MaskDevices, at: u64) -> Result<Mask, EntryError> {
        let (mut new, mut next) = (BTreeSet::new(), mask.clone());
        for bytes in &change.remove {
            let key = key(bytes)?;
            if next.keys.remove(&key).is_none() {
                return Err(EntryError::NotFound("device"));
            }
            next.gone.insert(key, at);
        }
        let listed = self.listed(mask.id(), mask.root(), &change.add, &mut new, at)?;
        next.keys.extend(listed);
        if next.keys.len() > MAX_MASK_KEYS {
            return Err(EntryError::Limit("devices"));
        }
        if !change.new_root.is_empty() {
            next.roots.push(self.unused(&change.new_root, &mut new)?);
        } else if !change.remove.is_empty() && !signs_out(change) {
            return Err(EntryError::Invalid(
                "whoever takes another device off brings a new root",
            ));
        }
        if next == *mask {
            return Err(EntryError::Invalid("the change changes nothing"));
        }
        Ok(next)
    }
}

/// Whether `change` takes one key off and does nothing else, which that key
/// itself may sign.
fn signs_out(change: &pb::MaskDevices) -> bool {
    change.remove.len() == 1 && change.add.is_empty() && change.new_root.is_empty()
}

impl Mask {
    pub fn id(&self) -> &PublicKey {
        &self.roots[0]
    }

    /// The root that approves what comes next.
    pub fn root(&self) -> &PublicKey {
        self.roots.last().expect("a mask begins with one")
    }

    /// The keys listed now.
    pub fn keys(&self) -> &BTreeMap<PublicKey, MaskKey> {
        &self.keys
    }

    /// The key it came in with, whose proof says for good whose the mask is.
    pub fn first(&self) -> (&PublicKey, &MaskKey) {
        (&self.first.0, &self.first.1)
    }

    /// Whether `there`, the same mask in another record of this log, goes on
    /// from this one: no key taken off here is back, and no root stands that
    /// was replaced here.
    fn goes_on(&self, there: &Self) -> bool {
        self.id() == there.id()
            && there.roots.contains(self.root())
            && !there.keys.keys().any(|key| self.gone.contains_key(key))
    }

    /// Whether this one went on from `there`.
    fn holds(&self, there: &Self) -> bool {
        let knows = |key| self.keys.contains_key(key) || self.gone.contains_key(key);
        self.roots.starts_with(&there.roots) && there.keys.keys().all(knows)
    }

    /// Whether `there` lists what was taken off here, or has a root that was
    /// replaced here.
    fn lacked_by(&self, there: &Self) -> bool {
        let older = self.root() != there.root() && self.roots.contains(there.root());
        older || there.keys.keys().any(|key| self.gone.contains_key(key))
    }
}

impl Behind {
    /// What the member is called by in the log.
    pub fn id(&self) -> &PublicKey {
        match self {
            Behind::Account(account) => account.account(),
            Behind::Mask(mask) => mask.id(),
        }
    }

    /// The account, where the log names it.
    pub fn known(&self) -> Option<&Arc<AccountState>> {
        match self {
            Behind::Account(account) => Some(account),
            Behind::Mask(_) => None,
        }
    }

    pub fn mask(&self) -> Option<&Arc<Mask>> {
        match self {
            Behind::Account(_) => None,
            Behind::Mask(mask) => Some(mask),
        }
    }

    pub fn is_bot(&self) -> bool {
        self.known().is_some_and(|account| account.is_bot())
    }

    /// Whether `device` signs for them now: a device's key, or where they go by
    /// a mask its key in the conversation.
    pub fn lists(&self, device: &PublicKey) -> bool {
        match self {
            Behind::Account(account) => account.device(device).is_some(),
            Behind::Mask(mask) => mask.keys.contains_key(device),
        }
    }

    /// Whether `device` was taken off.
    pub fn was_device(&self, device: &PublicKey) -> bool {
        match self {
            Behind::Account(account) => account.was_device(device),
            Behind::Mask(mask) => mask.gone.contains_key(device),
        }
    }

    /// Whether `device` is listed, or was taken off no earlier than `at`, give
    /// or take what clocks may differ by.
    pub fn had_device(&self, device: &PublicKey, at: u64) -> bool {
        match self {
            Behind::Account(account) => account.had_device(device, at),
            Behind::Mask(mask) => {
                let left = mask.gone.get(device);
                mask.keys.contains_key(device) || left.is_some_and(|left| at <= self.until(*left))
            }
        }
    }

    /// The last moment that may be before what the log dates `left`, by clocks
    /// that differ. Among masks it says the day alone, and what was sent before
    /// on that day stays theirs.
    pub(super) fn until(&self, left: u64) -> u64 {
        let day = match self {
            Behind::Account(_) => 0,
            Behind::Mask(_) => DAY - 1,
        };
        left.saturating_add(day + CLOCKS_DIFFER_SECONDS)
    }

    /// Whether `way` approves for them what is signed at `at`: the password or
    /// recovery key, or where they go by a mask its root.
    pub fn is_way(&self, way: &PublicKey, at: u64) -> bool {
        match self {
            Behind::Account(account) => account.which_way(way, at).is_some(),
            Behind::Mask(mask) => mask.root() == way,
        }
    }

    /// The same, where another record has `there` for them: what approves there
    /// counts if that one goes on from this.
    pub(super) fn takes_way(&self, way: &PublicKey, at: u64, there: Option<&Self>) -> bool {
        self.is_way(way, at)
            || there.is_some_and(|there| {
                let since = match (self, there) {
                    // Any root it got since: the entry may bring the next.
                    (Behind::Mask(mine), Behind::Mask(there)) => { there.roots.iter() }
                        .skip_while(|root| *root != mine.root())
                        .any(|root| root == way),
                    _ => there.is_way(way, at),
                };
                since && self.goes_on(there)
            })
    }

    /// The devices that sign for them now.
    pub fn devices(&self) -> impl Iterator<Item = &PublicKey> {
        let account = self.known().into_iter();
        let mask = self.mask().into_iter();
        (account.flat_map(|a| a.devices().keys())).chain(mask.flat_map(|m| m.keys.keys()))
    }

    /// Those and the ones taken off.
    pub fn devices_ever(&self) -> impl Iterator<Item = &PublicKey> {
        let account = self.known().into_iter();
        let mask = self.mask().into_iter();
        let masks = mask.flat_map(|m| m.keys.keys().chain(m.gone.keys()));
        (account.flat_map(|a| a.devices_ever())).chain(masks)
    }

    /// Whether `there`, the same in another record, takes this one further or
    /// its place.
    pub(super) fn goes_on(&self, there: &Self) -> bool {
        match (self, there) {
            (Behind::Account(mine), Behind::Account(there)) => {
                let offer = mine.offer_all(there);
                matches!(offer, Ok(Offer::Newer(_) | Offer::Replaces(_)))
            }
            (Behind::Mask(mine), Behind::Mask(there)) => mine != there && mine.goes_on(there),
            _ => false,
        }
    }

    /// Whether who holds this one takes `there` too: it is the same, a part of
    /// it, or what the rules let take its place.
    pub(super) fn follows(&self, there: &Self) -> bool {
        match (self, there) {
            (Behind::Account(mine), Behind::Account(there)) => {
                let offer = mine.offer_all(there);
                matches!(
                    offer,
                    Ok(Offer::Known | Offer::Newer(_) | Offer::Replaces(_))
                )
            }
            (Behind::Mask(mine), Behind::Mask(there)) => mine.holds(there) || mine.goes_on(there),
            _ => false,
        }
    }

    /// Whether devices count in `there`, the same in another record, that were
    /// taken off here, or keys that were replaced here. With what makes it so
    /// there as well, if somebody else can write that: what a mask lacks only
    /// its own devices do again, as it takes the root.
    pub(super) fn lacked_by(&self, there: &Self) -> Option<Option<PbChange>> {
        match (self, there) {
            (Behind::Account(mine), Behind::Account(theirs)) => {
                let goes_on = there.goes_on(self);
                let renewed = goes_on && mine.secrets() != theirs.secrets();
                let off =
                    |d: &PublicKey| mine.device(d).is_none() && (goes_on || mine.was_device(d));
                (renewed || theirs.devices().keys().any(off))
                    .then(|| goes_on.then(|| PbChange::Account(mine.to_proto(0))))
            }
            (Behind::Mask(mine), Behind::Mask(theirs)) => mine.lacked_by(theirs).then_some(None),
            _ => None,
        }
    }
}

impl Community {
    /// The mask that founded this conversation, where its members go by masks:
    /// what each consent and proof in it names.
    pub fn mask_space(&self) -> Option<&PublicKey> {
        self.masks.as_ref().map(|masks| &masks.space)
    }

    /// What an entry made `now` and next is dated to. Whoever made the last one
    /// may have a clock some minutes ahead, and none may be dated before it.
    pub fn dated(&self, now: u64) -> u64 {
        self.by_day(now).max(self.head_time)
    }

    /// `now` as this log's dates are to be compared with it.
    pub(super) fn by_day(&self, now: u64) -> u64 {
        match self.masks {
            Some(_) => day_of(now),
            None => now,
        }
    }

    /// Refuses an entry among masks that says more of its time than the day.
    pub(super) fn check_day(at: u64) -> Result<(), EntryError> {
        match at == day_of(at) {
            true => Ok(()),
            false => Err(EntryError::Invalid(
                "an entry among masks is dated to the day",
            )),
        }
    }

    /// Who founds a conversation of masks by `found`, made at `at`; and what it
    /// holds of them.
    pub(super) fn founding_mask(
        author: &PublicKey,
        found: &pb::Found,
        at: u64,
    ) -> Result<(Behind, Masks), EntryError> {
        if found.kind == pb::SpaceKind::Community as i32 {
            return Err(EntryError::Invalid(ACCOUNTS));
        }
        if !found.steps.is_empty() {
            return Err(EntryError::Invalid(NO_ACCOUNTS));
        }
        if !found.sealed_own_name.is_empty() {
            return Err(EntryError::Invalid(NO_NAMES));
        }
        Self::check_day(at)?;
        // Without one nobody could read whose mask it is.
        if found.names_key_id.len() != size_of::<KeyId>() {
            return Err(EntryError::Invalid("a conversation names its names key"));
        }
        let mut masks = Masks {
            space: *author,
            used: BTreeSet::new(),
        };
        let mask = masks.comes_in(author, &found.root, &found.devices, at)?;
        masks.note(&mask);
        Ok((Behind::Mask(Arc::new(mask)), masks))
    }

    /// Refuses what has no place where the members go by accounts, or by masks.
    pub(super) fn check_masks(&self, change: &PbChange, at: u64) -> Result<(), EntryError> {
        if self.masks.is_none() {
            let masked = match change {
                PbChange::MaskDevices(_) => true,
                PbChange::Join(c) => !c.root.is_empty() || !c.devices.is_empty(),
                _ => false,
            };
            return match masked {
                true => Err(EntryError::Invalid(ACCOUNTS)),
                false => Ok(()),
            };
        }
        match change {
            PbChange::Account(_)
            | PbChange::AddBot(_)
            | PbChange::EditBot(_)
            | PbChange::RemoveBot(_)
            | PbChange::TakeOver(_)
            | PbChange::Deputy(_) => Err(EntryError::Invalid(NO_ACCOUNTS)),
            // Its end would say when it was made.
            PbChange::Timeout(_) => Err(EntryError::Invalid(ONLY_COMMUNITY)),
            PbChange::SetNickname(_) => Err(EntryError::Invalid(NO_NAMES)),
            PbChange::Join(c) if !c.sealed_name.is_empty() => Err(EntryError::Invalid(NO_NAMES)),
            PbChange::Join(c) if !c.steps.is_empty() => Err(EntryError::Invalid(NO_ACCOUNTS)),
            // A code that is shown, the server could use again itself.
            PbChange::CreateInvite(c) if c.code_key.is_empty() || !c.invitee.is_empty() => Err(
                EntryError::Invalid("an invite to a conversation has a code key and names nobody"),
            ),
            PbChange::CreateInvite(c)
                if c.max_uses != 1
                    || c.expires_at == 0
                    || c.expires_at != day_of(c.expires_at)
                    || !(day_of(at)..=day_of(at).saturating_add(INVITE_LASTS))
                        .contains(&c.expires_at) =>
            {
                Err(EntryError::Invalid(
                    "an invite to a conversation lets one in, and ends with a day of the next 31",
                ))
            }
            // So it stays one that is joined by invite alone.
            PbChange::SetCommunity(c) if !only_names(c) => Err(EntryError::Invalid(ONLY_NAMES)),
            _ => Ok(()),
        }
    }

    /// The mask as an entry by `author` at `at` leaves it, where that brings or
    /// changes it.
    pub(super) fn brings_mask(
        &self,
        author: &PublicKey,
        change: &PbChange,
        at: u64,
    ) -> Result<Option<Behind>, EntryError> {
        let Some(masks) = &self.masks else {
            return Ok(None);
        };
        let mask = match change {
            PbChange::Join(c) => masks.comes_in(author, &c.root, &c.devices, at)?,
            PbChange::MaskDevices(c) => masks.changed(self.mask(author)?, c, at)?,
            _ => return Ok(None),
        };
        Ok(Some(Behind::Mask(Arc::new(mask))))
    }

    fn mask(&self, member: &PublicKey) -> Result<&Arc<Mask>, EntryError> {
        let member = self.members.get(member).ok_or(EntryError::NotAMember)?;
        member.account.mask().ok_or(EntryError::Malformed)
    }

    /// Refuses an entry of a conversation of masks that is by no key of its
    /// author's, or not approved as it has to be. `brings` is what it makes of
    /// their mask.
    pub(super) fn check_mask_signer(
        &self,
        entry: &CommunityEntry,
        author: &PublicKey,
        brings: Option<&Behind>,
    ) -> Result<(), EntryError> {
        let device = key(&entry.device)?;
        let (listed, root) = match (&entry.change, brings) {
            // Its own key alone, and not somebody else's without a new root.
            (Some(PbChange::MaskDevices(c)), Some(_)) if signs_out(c) => {
                let own = c.remove[0] == entry.device;
                (own, Some(self.mask(author)?.root()))
            }
            (Some(PbChange::MaskDevices(_)), Some(after)) => {
                (after.lists(&device), Some(self.mask(author)?.root()))
            }
            (Some(PbChange::Join(_)), Some(after)) => (after.lists(&device), Some(after.id())),
            _ => (self.lists_device(author, &device), None),
        };
        if !listed {
            return Err(EntryError::UnlistedDevice);
        }
        approved_by(entry, root, Some(&self.root_hash))
    }

    /// Notes the keys of a mask that came in or changed, so that none comes
    /// again.
    pub(super) fn note_mask(&mut self, behind: &Behind) {
        if let (Some(masks), Some(mask)) = (&mut self.masks, behind.mask()) {
            Arc::make_mut(masks).note(mask);
        }
    }

    pub(super) fn change_mask(
        &mut self,
        cx: &Context,
        c: &pb::MaskDevices,
    ) -> Result<Effect, EntryError> {
        let after = cx.brings.clone().ok_or(EntryError::Malformed)?;
        let member = self.members.get_mut(&cx.author);
        let member = member.ok_or(EntryError::NotAMember)?;
        let was = std::mem::replace(&mut member.account, after.clone());
        self.note_mask(&after);
        self.relist(&cx.author, Some(&was));
        if !c.remove.is_empty() {
            self.rights = cx.sequence;
            self.names_key_due = true;
        }
        if !c.new_root.is_empty() {
            // Whoever knew the last one may have made them, or hold their links,
            // which carry the names key.
            self.end_invites_of(&cx.author);
            self.names_key_due = true;
        }
        Ok(Effect::MemberChanged(cx.author))
    }
}

impl Masks {
    fn note(&mut self, mask: &Mask) {
        self.used.extend(mask.roots.iter().chain(mask.keys.keys()));
    }
}

const NO_NAMES: &str = "what somebody is called here is in their mask's proof";
const ACCOUNTS: &str = "the members go by their accounts here";
const ONLY_COMMUNITY: &str = "only a community has members who are timed out";
const NO_ACCOUNTS: &str = "the members go by masks here, and nothing names an account";
