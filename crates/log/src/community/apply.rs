//! What an entry changes.

use moose_identity::proof::DAY;

use super::hashed::held;
use super::*;

pub(super) fn check_text(
    text: &str,
    min: usize,
    max: usize,
    what: &'static str,
) -> Result<(), EntryError> {
    let length = text.chars().count();
    if length < min || length > max || text.chars().any(char::is_control) {
        return Err(EntryError::Limit(what));
    }
    Ok(())
}

/// `tags` as `channel` keeps them, if it may be given them in place of its own.
fn check_tags(channel: &Channel, tags: &[pb::ForumTag]) -> Result<Vec<Tag>, EntryError> {
    if !channel.forum {
        return Err(EntryError::Invalid("only a forum has tags"));
    }
    if tags.len() > MAX_TAGS {
        return Err(EntryError::Limit("tags"));
    }
    let mut ids = BTreeSet::new();
    for tag in tags {
        if tag.id == 0 || !ids.insert(tag.id) {
            return Err(EntryError::Invalid("a tag needs an id of its own, not 0"));
        }
        check_text(&tag.name, 1, MAX_TAG_NAME, "tag name")?;
    }
    let tags = tags.iter().map(|tag| {
        Ok(Tag {
            id: tag.id,
            name: tag.name.clone(),
            name_hash: held(&tag.name_hash)?,
        })
    });
    tags.collect()
}

pub(super) fn level_of(level: i32) -> Option<Verification> {
    match pb::VerificationLevel::try_from(level) {
        Ok(pb::VerificationLevel::None) => Some(Verification::None),
        Ok(pb::VerificationLevel::Wait) => Some(Verification::Wait),
        Ok(pb::VerificationLevel::Approval) => Some(Verification::Approval),
        Err(_) => None,
    }
}

impl Community {
    /// Ends the invites of `who`, whom others removed.
    pub(super) fn end_invites_of(&mut self, who: &PublicKey) {
        let theirs = |_: &Hash, invite: &Invite| invite.creator == *who && !invite.maker_removed;
        self.invites
            .change_each(theirs, |invite| invite.maker_removed = true);
    }

    pub(super) fn check_automod(&self, rules: &pb::AutomodRules) -> Result<(), EntryError> {
        let roles: BTreeSet<Id> = self.roles.keys().copied().collect();
        let channels: BTreeSet<Id> = self.channels.keys().copied().collect();
        crate::automod::check_rules(rules, &roles, &channels)?;
        Ok(())
    }

    /// Whether a `Timeout` marked as an approval, to `until`, approves
    /// `member` at `time`: they aren't approved or timed out, and `until`
    /// is the past time an approval carries (1, or 2 where theirs is 1).
    pub(super) fn approval_holds(&self, member: &PublicKey, until: u64, time: u64) -> bool {
        self.members.get(member).is_some_and(|m| {
            let expected = if m.timeout_until == 1 { 2 } else { 1 };
            !m.approved && m.timeout_until <= time && until == expected
        })
    }

    pub(super) fn require_member(&self, who: &PublicKey) -> Result<(), EntryError> {
        if self.members.contains_key(who) {
            Ok(())
        } else {
            Err(EntryError::NotAMember)
        }
    }

    pub(super) fn require(
        &self,
        who: &PublicKey,
        permission: Permissions,
    ) -> Result<(), EntryError> {
        self.require_member(who)?;
        if self.base_permissions(who).contains(permission) {
            Ok(())
        } else {
            Err(EntryError::NotPermitted)
        }
    }

    /// The author may act on `target` only if their highest role is above
    /// the target's highest role; nobody acts on the owner but the owner.
    pub(super) fn require_above(
        &self,
        author: &PublicKey,
        target: &PublicKey,
    ) -> Result<(), EntryError> {
        if *target == self.owner && !self.acts_as_owner(author) {
            return Err(EntryError::Hierarchy);
        }
        if self.acts_as_owner(author) || self.rank(author) > self.rank(target) {
            Ok(())
        } else {
            Err(EntryError::Hierarchy)
        }
    }

    /// Whether `author` may act on `target`, by rank alone.
    pub fn stands_above(&self, author: &PublicKey, target: &PublicKey) -> bool {
        self.require_above(author, target).is_ok()
    }

    pub(super) fn require_role_below(
        &self,
        author: &PublicKey,
        role: Id,
    ) -> Result<(), EntryError> {
        let rank = self.role_rank(role).ok_or(EntryError::NotFound("role"))?;
        if self.acts_as_owner(author) || self.rank(author) > rank {
            Ok(())
        } else {
            Err(EntryError::Hierarchy)
        }
    }

    /// Nobody may grant a permission they do not hold themselves.
    pub(super) fn require_grantable(
        &self,
        author: &PublicKey,
        granted: Permissions,
    ) -> Result<(), EntryError> {
        if self.base_permissions(author).contains(granted) {
            Ok(())
        } else {
            Err(EntryError::NotPermitted)
        }
    }

    pub(super) fn check_capacity(&self) -> Result<(), EntryError> {
        if self.channels.len() + self.categories.len() >= MAX_CHANNELS_AND_CATEGORIES {
            return Err(EntryError::Limit("channels and categories"));
        }
        Ok(())
    }

    /// Whether there was one; its channels keep the overwrites they had
    /// through it.
    pub(super) fn drop_category(&mut self, id: Id) -> bool {
        let Some(category) = self.categories.remove(&id) else {
            return false;
        };
        let within = |_: &Id, channel: &Channel| channel.category == Some(id);
        self.channels.change_each(within, |channel| {
            if channel.synced {
                channel.overwrites = category.overwrites.clone();
            }
            channel.category = None;
            channel.synced = false;
        });
        true
    }

    pub(super) fn drop_role(&mut self, id: Id) {
        self.roles.remove(&id);
        self.role_order.retain(|&role| role != id);
        self.members.change_each(
            |_, member| member.roles.contains(&id),
            |member| {
                member.roles.remove(&id);
            },
        );
        self.change_sets_of(&Subject::Role(id), |set, subject| {
            set.remove(subject);
        });
    }

    /// Changes what every channel and category sets for `whose`, where it does.
    pub(super) fn change_sets_of(
        &mut self,
        whose: &Subject,
        mut change: impl FnMut(&mut BTreeMap<Subject, Overwrite>, &Subject),
    ) {
        self.channels.change_each(
            |_, channel| channel.overwrites.contains_key(whose),
            |channel| change(&mut channel.overwrites, whose),
        );
        self.categories.change_each(
            |_, category| category.overwrites.contains_key(whose),
            |category| change(&mut category.overwrites, whose),
        );
    }

    pub(super) fn change(&mut self, cx: &Context, change: PbChange) -> Result<Effect, EntryError> {
        let author = cx.author;
        self.check_bot_author(&author, &change)?;
        match change {
            PbChange::Found(_) => Err(EntryError::NotFounding),
            PbChange::AddBot(c) => self.add_bot(cx, c),
            PbChange::EditBot(c) => self.edit_bot(cx, c),
            PbChange::RemoveBot(c) => self.remove_bot(cx, c),
            // Webhook entries, in older logs alone: replayed as
            // nothing, and refused as new ones ([`Community::check_new`]).
            PbChange::CreateWebhook(_)
            | PbChange::RotateWebhook(_)
            | PbChange::DeleteWebhook(_) => Ok(Effect::None),
            PbChange::SetCommunity(c) => {
                self.require(&author, Permissions::MANAGE_SERVER)?;
                if let Some(name) = &c.name {
                    check_text(name, 1, MAX_NAME, "name")?;
                }
                if let Some(icon) = &c.icon
                    && !(icon.is_empty() || icon.len() == 32)
                {
                    return Err(EntryError::Invalid("an icon is a 32-byte blob hash"));
                }
                let policy = match c.join_policy {
                    None => None,
                    Some(p) => Some(match pb::JoinPolicy::try_from(p) {
                        Ok(pb::JoinPolicy::InviteOnly) => JoinPolicy::InviteOnly,
                        Ok(pb::JoinPolicy::Open) => JoinPolicy::Open,
                        Err(_) => return Err(EntryError::Invalid("unknown join policy")),
                    }),
                };
                if let Some(name) = c.name {
                    self.name = name;
                    self.sealed_name = c.sealed_name.unwrap_or_default();
                }
                if self.names_key_id.is_none() {
                    self.names_key_id = c.names_key_id.and_then(|id| id.as_slice().try_into().ok());
                    self.names_key_newest = self.names_key_id;
                    self.names_ids.extend(self.names_key_id);
                    // Nobody gone was ever given it.
                    self.names_key_due &= self.names_key_id.is_none();
                }
                if let Some(icon) = c.icon {
                    self.icon = icon;
                }
                if let Some(policy) = policy {
                    self.join_policy = policy;
                }
                if let Some(days) = c.retention_days {
                    self.retention_days = days;
                }
                // Fields that break their limits are skipped (check_new).
                if let Some(seconds) = c.message_timer_seconds
                    && self.sets_timer(&author, seconds)
                {
                    if self.message_timer != 0 {
                        // Sent at any time of that day, among masks.
                        let day = self.masks.as_ref().map_or(0, |_| DAY);
                        let last = cx.time.saturating_add(day + u64::from(self.message_timer));
                        self.timed_until = self.timed_until.max(last);
                    }
                    self.message_timer = seconds;
                }
                if let Some(level) = c.verification_level.and_then(level_of)
                    && !self.is_conversation()
                {
                    if level == Verification::Approval && self.verification != level {
                        self.members
                            .change_each(|_, m| !m.approved, |m| m.approved = true);
                    }
                    self.verification = level;
                }
                if let Some(rules) = c.sealed_automod
                    && !self.is_conversation()
                {
                    self.sealed_automod = rules;
                }
                if let Some(to) = c.offer_to
                    && self.offer_stands(&author, &to, cx.time)
                {
                    self.offered_to = key(&to).ok();
                    self.offered_by = self.offered_to.and(cx.approver);
                    self.offer_changed = cx.sequence;
                }
                Ok(Effect::None)
            }
            PbChange::CreateCategory(c) => {
                self.require(&author, Permissions::MANAGE_CHANNELS)?;
                check_text(&c.name, 1, MAX_NAME, "name")?;
                self.check_capacity()?;
                self.categories.insert(
                    cx.sequence,
                    Category {
                        name_hash: held(&c.name_hash)?,
                        name: c.name,
                        position: c.position,
                        overwrites: BTreeMap::new(),
                    },
                );
                Ok(Effect::None)
            }
            PbChange::EditCategory(c) => {
                self.require(&author, Permissions::MANAGE_CHANNELS)?;
                if let Some(name) = &c.name {
                    check_text(name, 1, MAX_NAME, "name")?;
                }
                let hash = held(&c.name_hash.unwrap_or_default())?;
                let category = self
                    .categories
                    .get_mut(&c.category)
                    .ok_or(EntryError::NotFound("category"))?;
                if let Some(name) = c.name {
                    category.name = name;
                    category.name_hash = hash;
                }
                if let Some(position) = c.position {
                    category.position = position;
                }
                Ok(Effect::None)
            }
            PbChange::DeleteCategory(c) => {
                self.require(&author, Permissions::MANAGE_CHANNELS)?;
                if !self.drop_category(c.category) {
                    return Err(EntryError::NotFound("category"));
                }
                Ok(Effect::None)
            }
            PbChange::CreateChannel(c) => {
                self.require(&author, Permissions::MANAGE_CHANNELS)?;
                check_text(&c.name, 1, MAX_NAME, "name")?;
                check_text(&c.topic, 0, MAX_TOPIC, "topic")?;
                self.check_capacity()?;
                let kind = match pb::ChannelKind::try_from(c.kind) {
                    Ok(pb::ChannelKind::Text) => ChannelKind::Text,
                    Ok(pb::ChannelKind::Voice) => ChannelKind::Voice,
                    Err(_) => return Err(EntryError::Invalid("unknown channel kind")),
                };
                let category = match c.category {
                    0 => None,
                    id if self.categories.contains_key(&id) => Some(id),
                    _ => return Err(EntryError::NotFound("category")),
                };
                let (name_hash, topic_hash) = (held(&c.name_hash)?, held(&c.topic_hash)?);
                self.channels.insert(
                    cx.sequence,
                    Channel {
                        forum: c.forum && kind == ChannelKind::Text,
                        library: c.library && !c.forum && kind == ChannelKind::Text,
                        tags: Vec::new(),
                        kind,
                        name: c.name,
                        topic: c.topic,
                        name_hash,
                        topic_hash,
                        category,
                        position: c.position,
                        synced: category.is_some(),
                        overwrites: BTreeMap::new(),
                        slowmode_seconds: if c.slowmode_seconds <= MAX_SLOWMODE_SECONDS {
                            c.slowmode_seconds
                        } else {
                            0
                        },
                    },
                );
                Ok(Effect::ChannelsChanged(vec![cx.sequence]))
            }
            PbChange::EditChannel(c) => {
                // An entry of an earlier version may set `signed_until`,
                // which changes nothing. Who moderates the channel could
                // write one that sets nothing else.
                let signed_alone = pb::EditChannel {
                    channel: c.channel,
                    signed_until: c.signed_until,
                    ..Default::default()
                };
                let moderated = c.signed_until.is_some()
                    && c == signed_alone
                    && self
                        .channel_permissions(&author, c.channel, cx.time)
                        .contains(Permissions::MANAGE_MESSAGES);
                if !moderated {
                    self.require(&author, Permissions::MANAGE_CHANNELS)?;
                }
                if let Some(name) = &c.name {
                    check_text(name, 1, MAX_NAME, "name")?;
                }
                if let Some(topic) = &c.topic {
                    check_text(topic, 0, MAX_TOPIC, "topic")?;
                }
                let category = match c.category {
                    None => None,
                    Some(0) => Some(None),
                    Some(id) if self.categories.contains_key(&id) => Some(Some(id)),
                    Some(_) => return Err(EntryError::NotFound("category")),
                };
                let conversation = self.is_conversation();
                let channel = self
                    .channels
                    .get_mut(&c.channel)
                    .ok_or(EntryError::NotFound("channel"))?;
                let tags = match &c.tags {
                    None => None,
                    Some(tags) => Some(check_tags(channel, &tags.tags)?),
                };
                let name_hash = held(&c.name_hash.unwrap_or_default())?;
                let topic_hash = held(&c.topic_hash.unwrap_or_default())?;
                if c.signed_until.is_some() && (conversation || channel.kind != ChannelKind::Text) {
                    return Err(EntryError::Invalid(
                        "only a community's text channel had `signed_until`",
                    ));
                }
                let access_before = (channel.category, channel.synced);
                if let Some(name) = c.name {
                    channel.name = name;
                    channel.name_hash = name_hash;
                }
                if let Some(topic) = c.topic {
                    channel.topic = topic;
                    channel.topic_hash = topic_hash;
                }
                if let Some(tags) = tags {
                    channel.tags = tags;
                }
                if let Some(position) = c.position {
                    channel.position = position;
                }
                if let Some(category) = category {
                    channel.category = category;
                }
                if let Some(synced) = c.synced_with_category {
                    channel.synced = synced;
                }
                if let Some(seconds) = c.slowmode_seconds
                    && seconds <= MAX_SLOWMODE_SECONDS
                {
                    channel.slowmode_seconds = seconds;
                }
                if channel.category.is_none() {
                    channel.synced = false;
                }
                let changed = access_before != (channel.category, channel.synced);
                Ok(if changed {
                    Effect::ChannelsChanged(vec![c.channel])
                } else {
                    Effect::None
                })
            }
            PbChange::DeleteChannel(c) => {
                self.require(&author, Permissions::MANAGE_CHANNELS)?;
                self.channels
                    .remove(&c.channel)
                    .ok_or(EntryError::NotFound("channel"))?;
                self.drop_grants(c.channel);
                Ok(Effect::ChannelsChanged(vec![]))
            }
            PbChange::CreateRole(c) => {
                self.require(&author, Permissions::MANAGE_ROLES)?;
                check_text(&c.name, 1, MAX_NAME, "name")?;
                if self.roles.len() >= MAX_ROLES {
                    return Err(EntryError::Limit("roles"));
                }
                let permissions = Permissions::from_bits(c.permissions);
                self.require_grantable(&author, permissions)?;
                self.roles.insert(
                    cx.sequence,
                    Role {
                        name: c.name,
                        sealed_name: c.sealed_name,
                        color: c.color,
                        permissions,
                        hoist: c.hoist,
                        mentionable: c.mentionable,
                    },
                );
                // New roles start just above @everyone.
                self.role_order.insert(1, cx.sequence);
                Ok(Effect::None)
            }
            PbChange::EditRole(c) => {
                self.require(&author, Permissions::MANAGE_ROLES)?;
                self.require_role_below(&author, c.role)?;
                if let Some(name) = &c.name {
                    if c.role == EVERYONE {
                        return Err(EntryError::Invalid("@everyone cannot be renamed"));
                    }
                    check_text(name, 1, MAX_NAME, "name")?;
                }
                let permissions = c.permissions.map(Permissions::from_bits);
                if let Some(p) = permissions {
                    let current = self.roles[&c.role].permissions;
                    self.require_grantable(&author, p.minus(current))?;
                }
                let role = self
                    .roles
                    .get_mut(&c.role)
                    .ok_or(EntryError::NotFound("role"))?;
                if let Some(name) = c.name {
                    role.name = name;
                    role.sealed_name = c.sealed_name.unwrap_or_default();
                }
                if let Some(color) = c.color {
                    role.color = color;
                }
                if let Some(p) = permissions {
                    role.permissions = p;
                }
                if let Some(hoist) = c.hoist {
                    role.hoist = hoist;
                }
                if let Some(mentionable) = c.mentionable {
                    role.mentionable = mentionable;
                }
                Ok(if permissions.is_some() {
                    Effect::AccessChanged
                } else {
                    Effect::None
                })
            }
            PbChange::DeleteRole(c) => {
                self.require(&author, Permissions::MANAGE_ROLES)?;
                if c.role == EVERYONE {
                    return Err(EntryError::Invalid("@everyone cannot be deleted"));
                }
                self.require_role_below(&author, c.role)?;
                self.drop_role(c.role);
                Ok(Effect::AccessChanged)
            }
            PbChange::MoveRole(c) => {
                self.require(&author, Permissions::MANAGE_ROLES)?;
                if c.role == EVERYONE {
                    return Err(EntryError::Invalid("@everyone cannot be moved"));
                }
                self.require_role_below(&author, c.role)?;
                let target = c.position as usize;
                if target < 1 || target >= self.role_order.len() {
                    return Err(EntryError::Invalid("position out of range"));
                }
                // The role must stay below the author after the move.
                if !self.acts_as_owner(&author) && target >= self.rank(&author) {
                    return Err(EntryError::Hierarchy);
                }
                self.role_order.retain(|&id| id != c.role);
                self.role_order.insert(target, c.role);
                Ok(Effect::None)
            }
            PbChange::SetMemberRoles(c) => {
                self.require(&author, Permissions::MANAGE_ROLES)?;
                let member = key(&c.member)?;
                self.require_member(&member)?;
                if self.is_bot(&member) {
                    return Err(EntryError::Invalid("a bot's grants are set with EditBot"));
                }
                let wanted: BTreeSet<Id> = c.roles.into_iter().collect();
                if wanted.contains(&EVERYONE) {
                    return Err(EntryError::Invalid("@everyone is implicit"));
                }
                let current = self.members[&member].roles.clone();
                if wanted == current {
                    return Err(EntryError::Invalid("the roles change nothing"));
                }
                for role in wanted.symmetric_difference(&current) {
                    self.require_role_below(&author, *role)?;
                }
                for role in wanted.difference(&current) {
                    self.require_grantable(&author, self.roles[role].permissions)?;
                }
                if member != author {
                    self.require_above(&author, &member)?;
                }
                self.members.get_mut(&member).expect("checked").roles = wanted;
                Ok(Effect::MemberChanged(member))
            }
            PbChange::SetOverwrite(c) => {
                let allow = Permissions::from_bits(c.allow);
                let deny = Permissions::from_bits(c.deny);
                if !allow.minus(Permissions::CHANNEL).is_empty()
                    || !deny.minus(Permissions::CHANNEL).is_empty()
                {
                    return Err(EntryError::Invalid(
                        "overwrites hold channel permissions only",
                    ));
                }
                if allow.0 & deny.0 != 0 {
                    return Err(EntryError::Invalid(
                        "a permission cannot be both allowed and denied",
                    ));
                }
                self.require(&author, Permissions::MANAGE_ROLES)?;
                self.require_grantable(&author, allow.union(deny))?;
                let subject = match c.subject.ok_or(EntryError::Malformed)? {
                    pb::set_overwrite::Subject::Role(role) => {
                        self.require_role_below(&author, role).or_else(|e| {
                            // Anyone allowed to manage roles may set @everyone's overwrite.
                            if role == EVERYONE { Ok(()) } else { Err(e) }
                        })?;
                        Subject::Role(role)
                    }
                    pb::set_overwrite::Subject::Member(m) => {
                        let member = key(&m)?;
                        self.require_member(&member)?;
                        if self.is_bot(&member) {
                            return Err(EntryError::Invalid("a bot's grants are set with EditBot"));
                        }
                        if member != author {
                            self.require_above(&author, &member)?;
                        }
                        Subject::Member(member)
                    }
                };
                let target = c.target.ok_or(EntryError::Malformed)?;
                let overwrites = match target {
                    pb::set_overwrite::Target::Channel(id) => {
                        let channel = self
                            .channels
                            .get_mut(&id)
                            .ok_or(EntryError::NotFound("channel"))?;
                        // Editing a synced channel's overwrites un-syncs it,
                        // starting from the category's.
                        if channel.synced {
                            let inherited = channel
                                .category
                                .and_then(|c| self.categories.get(&c))
                                .map(|c| c.overwrites.clone())
                                .unwrap_or_default();
                            channel.overwrites = inherited;
                            channel.synced = false;
                        }
                        &mut channel.overwrites
                    }
                    pb::set_overwrite::Target::Category(id) => {
                        &mut self
                            .categories
                            .get_mut(&id)
                            .ok_or(EntryError::NotFound("category"))?
                            .overwrites
                    }
                };
                if allow.is_empty() && deny.is_empty() {
                    overwrites.remove(&subject);
                } else {
                    overwrites.insert(subject, Overwrite { allow, deny });
                }
                // The channels that take these overwrites: the one named, or the
                // category's synced channels.
                Ok(Effect::ChannelsChanged(match target {
                    pb::set_overwrite::Target::Channel(id) => vec![id],
                    pb::set_overwrite::Target::Category(id) => self
                        .channels
                        .iter()
                        .filter(|(_, ch)| ch.synced && ch.category == Some(id))
                        .map(|(&ch, _)| ch)
                        .collect(),
                }))
            }
            PbChange::CreateInvite(c) => {
                self.require(&author, Permissions::CREATE_INVITE)?;
                let hash: Hash = c
                    .code_hash
                    .as_slice()
                    .try_into()
                    .map_err(|_| EntryError::Malformed)?;
                if self.invites.contains_key(&hash) {
                    return Err(EntryError::Invalid("invite already exists"));
                }
                self.invites.insert(
                    hash,
                    Invite {
                        creator: author,
                        expires_at: c.expires_at,
                        max_uses: c.max_uses,
                        uses: 0,
                        revoked: false,
                        maker_removed: false,
                        created: cx.sequence,
                        invitee: (!c.invitee.is_empty())
                            .then(|| key(&c.invitee))
                            .transpose()?,
                        code_key: (!c.code_key.is_empty())
                            .then(|| key(&c.code_key))
                            .transpose()?,
                    },
                );
                Ok(Effect::None)
            }
            PbChange::RevokeInvite(c) => {
                let hash: Hash = c
                    .code_hash
                    .as_slice()
                    .try_into()
                    .map_err(|_| EntryError::Malformed)?;
                self.require_member(&author)?;
                let invite = self
                    .invites
                    .get(&hash)
                    .ok_or(EntryError::NotFound("invite"))?;
                if invite.revoked {
                    return Err(EntryError::Invalid("the invite is already revoked"));
                }
                if invite.creator != author {
                    self.require(&author, Permissions::MANAGE_SERVER)?;
                }
                self.invites.get_mut(&hash).expect("checked").revoked = true;
                // Its link may hold the names key.
                self.names_key_due = true;
                Ok(Effect::None)
            }
            PbChange::Join(c) => {
                if self.members.contains_key(&author) {
                    return Err(EntryError::Invalid("already a member"));
                }
                if self.bans.contains_key(&author) {
                    return Err(EntryError::Invalid("banned"));
                }
                if self.removed_bots.contains_key(&author) {
                    return Err(EntryError::Invalid("a removed bot can't join as a person"));
                }
                if self.members.len() >= self.member_limit() {
                    return Err(EntryError::Limit("members"));
                }
                let account = cx.brings.clone().ok_or(EntryError::Malformed)?;
                if account.is_bot() {
                    return Err(EntryError::Invalid("a bot can't join as a person"));
                }
                let invite = if let Some(hash) = invite_named(&c)? {
                    let invite = self
                        .invites
                        .get(&hash)
                        .ok_or(EntryError::NotFound("invite"))?;
                    // An invite with a code key is joined only by proving
                    // the code, so the log never holds a code anyone
                    // reading it could join with again.
                    match invite.code_key {
                        Some(_) if c.code_proof.is_empty() => {
                            return Err(EntryError::Invalid(
                                "this invite's code is proven, never shown",
                            ));
                        }
                        Some(code_key) => {
                            let proof = Signed {
                                body: invite_proof_body(&self.root_hash, &author, &self.head_hash),
                                signature: c.code_proof.clone(),
                                second: Vec::new(),
                            };
                            code_key.verify(Purpose::InviteProof, &proof).map_err(|_| {
                                EntryError::Invalid("the invite proof doesn't verify")
                            })?;
                        }
                        None if c.invite_code.is_empty() => {
                            return Err(EntryError::Invalid(
                                "this invite has no code key to prove",
                            ));
                        }
                        None => {}
                    }
                    if invite.revoked
                        || self.is_late(invite, cx.time)
                        || (invite.max_uses != 0 && invite.uses >= invite.max_uses)
                        || (self.masks.is_some() && self.maker_out(invite))
                    {
                        return Err(EntryError::Invalid("the invite is no longer valid"));
                    }
                    if invite.invitee.is_some_and(|invitee| invitee != author) {
                        return Err(EntryError::Invalid("the invite is for someone else"));
                    }
                    Some(hash)
                } else {
                    if self.join_policy != JoinPolicy::Open {
                        return Err(EntryError::Invalid("this community needs an invite"));
                    }
                    None
                };
                if let Some(hash) = invite {
                    self.invites.get_mut(&hash).expect("checked").uses += 1;
                }
                self.note_mask(&account);
                self.been_members.insert(author, ());
                self.gone.remove(&author);
                self.members.insert(
                    author,
                    Member {
                        roles: BTreeSet::new(),
                        nickname: String::new(),
                        sealed_nickname: c.sealed_name,
                        joined_at: cx.time,
                        joined_sequence: cx.sequence,
                        timeout_until: 0,
                        account,
                        approved: false,
                        bot: None,
                    },
                );
                self.relist(&author, None);
                Ok(Effect::MemberJoined(author))
            }
            PbChange::Leave(_) => {
                self.require_member(&author)?;
                if author == self.owner && !self.is_conversation() {
                    return Err(EntryError::Invalid("the owner cannot leave"));
                }
                let effect = self.drop_member(author, false, cx.time);
                if self.masks.is_some() {
                    self.end_invites_of(&author);
                }
                if author == self.owner {
                    self.pass_ownership();
                }
                Ok(effect)
            }
            PbChange::Kick(c) => {
                let member = key(&c.member)?;
                if member == author {
                    return Err(EntryError::Invalid("cannot kick yourself"));
                }
                self.require(&author, Permissions::KICK_MEMBERS)?;
                self.require_member(&member)?;
                self.require_above(&author, &member)?;
                let reason = held(&c.reason_hash)?;
                let effect = self.drop_member(member, false, cx.time);
                self.keep_reason(cx.sequence, reason, None);
                self.removed_by_others(&member, cx.sequence);
                self.end_invites_of(&member);
                Ok(effect)
            }
            PbChange::Ban(c) => {
                let member = key(&c.member)?;
                self.require(&author, Permissions::BAN_MEMBERS)?;
                check_text(&c.reason, 0, MAX_TOPIC, "reason")?;
                if member == author {
                    return Err(EntryError::Invalid("cannot ban yourself"));
                }
                if self.members.contains_key(&member) {
                    self.require_above(&author, &member)?;
                } else if member == self.owner {
                    return Err(EntryError::Hierarchy);
                }
                let reason = held(&c.reason_hash)?;
                let effect = self.drop_member(member, true, cx.time);
                self.removed_by_others(&member, cx.sequence);
                self.end_invites_of(&member);
                // They may have been given the names key without joining.
                self.names_key_due = true;
                self.bans.insert(member, c.reason);
                self.drop_ban_reason(&member);
                self.keep_reason(cx.sequence, reason, Some(member));
                Ok(effect)
            }
            PbChange::Unban(c) => {
                let member = key(&c.member)?;
                self.require(&author, Permissions::BAN_MEMBERS)?;
                self.bans
                    .remove(&member)
                    .ok_or(EntryError::NotFound("ban"))?;
                self.drop_ban_reason(&member);
                if let Some(gone) = self.gone.get_mut(&member) {
                    gone.timeout_until = 0;
                }
                Ok(Effect::None)
            }
            PbChange::Timeout(c) => {
                let member = key(&c.member)?;
                self.require(&author, Permissions::TIMEOUT_MEMBERS)?;
                self.require_member(&member)?;
                self.require_above(&author, &member)?;
                // An approval that doesn't hold reads as the plain timeout
                // releases before approvals read it as (check_new).
                let approve = c.approve && self.approval_holds(&member, c.until, cx.time);
                let reason = held(&c.reason_hash)?;
                let target = self.members.get_mut(&member).expect("checked");
                if target.timeout_until == c.until {
                    return Err(EntryError::Invalid("the timeout changes nothing"));
                }
                target.timeout_until = c.until;
                if approve {
                    target.approved = true;
                }
                self.keep_reason(cx.sequence, reason, None);
                Ok(Effect::None)
            }
            PbChange::SetNickname(c) => {
                let member = key(&c.member)?;
                self.require_member(&member)?;
                check_text(&c.nickname, 0, MAX_OWN_NAME, "name")?;
                if member == author {
                    self.require(&author, Permissions::CHANGE_NICKNAME)?;
                } else {
                    self.require(&author, Permissions::MANAGE_NICKNAMES)?;
                    self.require_above(&author, &member)?;
                }
                let target = self.members.get_mut(&member).expect("checked");
                // One written again under the same seal has the other
                // placeholder (`names::other_placeholder`).
                if (&target.nickname, &target.sealed_nickname) == (&c.nickname, &c.sealed_nickname)
                {
                    return Err(EntryError::Invalid("the name changes nothing"));
                }
                target.nickname = c.nickname;
                target.sealed_nickname = c.sealed_nickname;
                Ok(Effect::None)
            }
            PbChange::DeleteMessage(c) => {
                self.require_member(&author)?;
                if !self
                    .channel_permissions(&author, c.channel, cx.time)
                    .contains(Permissions::MANAGE_MESSAGES)
                {
                    return Err(EntryError::NotPermitted);
                }
                if c.message_id.is_empty() || c.message_id.len() > 64 {
                    return Err(EntryError::Malformed);
                }
                Ok(Effect::MessageDeleted {
                    channel: c.channel,
                    message_id: c.message_id,
                })
            }
            PbChange::Account(c) => {
                self.require_member(&author)?;
                let who = key(&c.account)?;
                let account = cx.brings.clone().ok_or(EntryError::Malformed)?;
                let member = self.members.get_mut(&who);
                let member = member.ok_or(EntryError::NotFound("member"))?;
                let was = std::mem::replace(&mut member.account, account);
                // What approved an offer is their way no more.
                if who == self.owner && self.offered_to.is_some() && !self.offer_holds(cx.time) {
                    self.offered_to = None;
                    self.offer_changed = cx.sequence;
                }
                self.relist(&who, Some(&was));
                Ok(Effect::MemberChanged(who))
            }
            PbChange::MaskDevices(c) => self.change_mask(cx, &c),
            PbChange::HubMove(_) | PbChange::LostBranch(_) | PbChange::ReplicaSet(_) => Err(
                EntryError::Invalid("a log stays on its server, which keeps no copies elsewhere"),
            ),
            PbChange::TakeOver(c) => {
                self.require_member(&author)?;
                if self.offered_to != Some(author)
                    || key(&c.from)? != self.owner
                    || !self.offer_holds(cx.time)
                {
                    return Err(EntryError::Invalid(
                        "the owner doesn't offer you the community, or not any more",
                    ));
                }
                if !self.may_own(&author, cx.time) {
                    return Err(EntryError::Invalid(
                        "a member who is timed out can't take over the community",
                    ));
                }
                self.owner_is(&author, cx.time);
                Ok(Effect::AccessChanged)
            }
            PbChange::Deputy(c) => {
                if self.is_conversation() {
                    return Err(EntryError::Invalid("only a community has a deputy"));
                }
                if !self.acts_as_owner(&author) {
                    return Err(EntryError::NotPermitted);
                }
                let deputy = match c.member.is_empty() {
                    true => None,
                    false => Some(key(&c.member)?),
                };
                if deputy == self.deputy {
                    return Err(EntryError::Invalid("the deputy is the same"));
                }
                if deputy.is_some_and(|who| !self.may_own(&who, cx.time)) {
                    return Err(EntryError::Invalid(
                        "only a member who isn't the owner, a bot or timed out can be the deputy",
                    ));
                }
                self.deputy = deputy;
                self.deputy_changed = cx.sequence;
                Ok(Effect::None)
            }
            PbChange::NewAddress(c) => self.is_to_be_at(cx, &c),
            PbChange::NewBeginning(c) => self.begin_anew(cx, c),
        }
    }
}
