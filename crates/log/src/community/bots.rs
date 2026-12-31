//! Bots: members whose permissions are exactly the per-channel grants an
//! admin signed (`AddBot`, `EditBot`), with no roles, no overwrites and no
//! community-wide permission. A bot is added by its card, which only the
//! bot can sign, so an admin adds exactly the keys the bot holds.

use std::collections::{BTreeMap, BTreeSet};

use moose_proto::Message;
use moose_proto::v1::{self as pb, Signed};

use super::{ChannelKind, Community, Context, Effect, EntryError, Id, Member, check_text, key};
use crate::permissions::Permissions;
use moose_crypto::keys::{PublicKey, Purpose, SigningKey};
use moose_identity::identity::KnownIdentity;

/// The most bots one community holds.
pub const MAX_BOTS: usize = 50;
/// The most commands one card lists.
pub const MAX_COMMANDS: usize = 25;
/// The longest bot name, in characters.
pub const MAX_BOT_NAME: usize = 32;

/// Whether a card may carry `name`: 1 to [`MAX_BOT_NAME`] characters, none
/// of them control characters.
pub fn valid_bot_name(name: &str) -> bool {
    check_text(name, 1, MAX_BOT_NAME, "bot name").is_ok()
}
const MAX_COMMAND_NAME: usize = 32;
const MAX_COMMAND_DESCRIPTION: usize = 100;

/// A bot's record: its card and what it may do where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bot {
    pub name: String,
    /// The X25519 key commands for it are sealed to.
    pub command_key: [u8; 32],
    /// Its commands, by name, with their descriptions.
    pub commands: BTreeMap<String, String>,
    /// Its permissions in each text channel it was granted, within
    /// [`Permissions::BOT`]; nothing anywhere else.
    pub grants: BTreeMap<Id, Permissions>,
    /// The member whose entry added it.
    pub added_by: PublicKey,
}

/// A card opened: the bot's identity as its document first shows it, and
/// what the card says.
pub struct Card {
    pub identity: KnownIdentity,
    pub name: String,
    pub command_key: [u8; 32],
    pub commands: BTreeMap<String, String>,
}

/// Opens a bot card: signed by the identity its document names, with a
/// valid name, command key and commands.
pub fn open_card(signed: &Signed) -> Result<Card, EntryError> {
    let card = pb::BotCard::decode(signed.body.as_slice()).map_err(|_| EntryError::Malformed)?;
    let document = card
        .identity_document
        .as_ref()
        .ok_or(EntryError::Malformed)?;
    let identity = KnownIdentity::first_seen(document)?;
    identity
        .current_key()
        .verify(Purpose::BotCard, signed)
        .map_err(|_| EntryError::BadSignature)?;
    if !valid_bot_name(&card.name) {
        return Err(EntryError::Limit("bot name"));
    }
    let command_key: [u8; 32] = card
        .command_key
        .as_slice()
        .try_into()
        .map_err(|_| EntryError::Invalid("a bot's command key is 32 bytes"))?;
    if card.commands.len() > MAX_COMMANDS {
        return Err(EntryError::Limit("bot commands"));
    }
    let mut commands = BTreeMap::new();
    for c in card.commands {
        if !valid_command_name(&c.name) {
            return Err(EntryError::Invalid(
                "a command name is 1 to 32 of a-z, 0-9, _ and -",
            ));
        }
        check_text(
            &c.description,
            0,
            MAX_COMMAND_DESCRIPTION,
            "command description",
        )?;
        if commands.insert(c.name, c.description).is_some() {
            return Err(EntryError::Invalid("a bot lists each command once"));
        }
    }
    Ok(Card {
        identity,
        name: card.name,
        command_key,
        commands,
    })
}

/// Whether `name` may name a command: 1 to 32 of `a-z 0-9 _ -`.
pub fn valid_command_name(name: &str) -> bool {
    (1..=MAX_COMMAND_NAME).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// Signs a bot card with the bot's identity key.
pub fn sign_card(
    identity: &SigningKey,
    document: Signed,
    name: &str,
    command_key: [u8; 32],
    commands: &[(String, String)],
) -> Signed {
    let card = pb::BotCard {
        identity_document: Some(document),
        name: name.to_owned(),
        command_key: command_key.to_vec(),
        commands: commands
            .iter()
            .map(|(name, description)| pb::BotCommand {
                name: name.clone(),
                description: description.clone(),
            })
            .collect(),
    };
    identity.sign(Purpose::BotCard, card.encode_to_vec())
}

impl Community {
    /// The bot record of `member`, if it is a bot.
    pub fn bot(&self, member: &PublicKey) -> Option<&Bot> {
        self.members.get(member)?.bot.as_ref()
    }

    pub fn is_bot(&self, member: &PublicKey) -> bool {
        self.bot(member).is_some()
    }

    /// The bots that may view `channel`.
    pub fn bots_viewing(&self, channel: Id) -> Vec<PublicKey> {
        self.members
            .iter()
            .filter(|(_, m)| {
                m.bot
                    .as_ref()
                    .and_then(|b| b.grants.get(&channel))
                    .is_some_and(|p| p.contains(Permissions::VIEW_CHANNEL))
            })
            .map(|(k, _)| *k)
            .collect()
    }

    /// Whether a bot of this community may not view `channel`: then not
    /// every member reads it, even where @everyone may view it.
    pub fn hides_from_a_bot(&self, channel: Id) -> bool {
        self.members.values().any(|m| {
            m.bot.as_ref().is_some_and(|b| {
                !b.grants
                    .get(&channel)
                    .is_some_and(|p| p.contains(Permissions::VIEW_CHANNEL))
            })
        })
    }

    /// Whether `member` holds the same permissions in every channel no
    /// overwrite touches, which reader work may then compute once: true of
    /// every person, false of a bot, whose grants differ per channel.
    pub fn same_in_untouched_channels(&self, member: &PublicKey) -> bool {
        !self.is_bot(member)
    }

    /// The entry kinds a bot may sign: leaving, and its own identity
    /// document's updates. Anything else from a bot is refused.
    pub(super) fn check_bot_author(
        &self,
        author: &PublicKey,
        change: &pb::community_entry::Change,
    ) -> Result<(), EntryError> {
        use pb::community_entry::Change as C;
        if !self.is_bot(author) {
            return Ok(());
        }
        match change {
            C::Leave(_) => Ok(()),
            C::UpdateIdentity(u) => {
                let document = u.document.as_ref().ok_or(EntryError::Malformed)?;
                let subject = moose_identity::identity::verify_document(document)?.identity_key;
                if subject == *author {
                    Ok(())
                } else {
                    Err(EntryError::NotPermitted)
                }
            }
            _ => Err(EntryError::NotPermitted),
        }
    }

    /// Checks grants as `author` may sign them: existing text channels,
    /// each once, bits within [`Permissions::BOT`], each held by the author
    /// in that channel.
    fn grants(
        &self,
        author: &PublicKey,
        grants: Vec<pb::ChannelGrant>,
        time: u64,
    ) -> Result<BTreeMap<Id, Permissions>, EntryError> {
        let mut out = BTreeMap::new();
        for g in grants {
            let channel = self
                .channels
                .get(&g.channel)
                .ok_or(EntryError::NotFound("channel"))?;
            if channel.kind != ChannelKind::Text {
                return Err(EntryError::Invalid("bots are granted text channels only"));
            }
            if g.permissions & !Permissions::BOT.0 != 0 || g.permissions == 0 {
                return Err(EntryError::Invalid(
                    "a bot may be granted View, Send, Read History, Attach and Embed only",
                ));
            }
            let permissions = Permissions(g.permissions);
            if !self
                .channel_permissions(author, g.channel, time)
                .contains(permissions)
            {
                return Err(EntryError::NotPermitted);
            }
            if out.insert(g.channel, permissions).is_some() {
                return Err(EntryError::Invalid("a grant names each channel once"));
            }
        }
        Ok(out)
    }

    fn require_bot_admin(&self, author: &PublicKey) -> Result<(), EntryError> {
        if self.is_conversation() {
            return Err(EntryError::Invalid("bots belong in communities only"));
        }
        self.require(author, Permissions::MANAGE_SERVER)
    }

    pub(super) fn add_bot(&mut self, cx: &Context, c: pb::AddBot) -> Result<Effect, EntryError> {
        self.require_bot_admin(&cx.author)?;
        let card = open_card(c.card.as_ref().ok_or(EntryError::Malformed)?)?;
        let bot = card.identity.current_key();
        if self.members.contains_key(&bot) {
            return Err(EntryError::Invalid("already a member"));
        }
        if self.bans.contains_key(&bot) {
            return Err(EntryError::Invalid("banned"));
        }
        if self.retired.contains(&bot) || self.disputed.contains_key(&bot) {
            return Err(EntryError::Invalid("this key was rotated away from"));
        }
        if self.members.len() >= self.member_limit() {
            return Err(EntryError::Limit("members"));
        }
        if self.members.values().filter(|m| m.bot.is_some()).count() >= MAX_BOTS {
            return Err(EntryError::Limit("bots"));
        }
        let grants = self.grants(&cx.author, c.grants, cx.time)?;
        self.removed_bots.remove(&bot);
        self.been_members.insert(bot);
        self.members.insert(
            bot,
            Member {
                roles: BTreeSet::new(),
                nickname: String::new(),
                sealed_nickname: Vec::new(),
                joined_at: cx.time,
                joined_sequence: cx.sequence,
                timeout_until: 0,
                identity: card.identity,
                // An admin chose it: no verification level holds it back.
                approved: true,
                bot: Some(Bot {
                    name: card.name,
                    command_key: card.command_key,
                    commands: card.commands,
                    grants,
                    added_by: cx.author,
                }),
            },
        );
        Ok(Effect::MemberJoined(bot))
    }

    pub(super) fn edit_bot(&mut self, cx: &Context, c: pb::EditBot) -> Result<Effect, EntryError> {
        self.require_bot_admin(&cx.author)?;
        let bot = key(&c.bot)?;
        let before = self.bot(&bot).ok_or(EntryError::NotFound("bot"))?.clone();
        let grants = self.grants(&cx.author, c.grants, cx.time)?;
        // Grants taken away need the same right as grants given: nobody
        // narrows what they could not have granted.
        for (channel, held) in &before.grants {
            let kept = grants.get(channel).copied().unwrap_or_default();
            let taken = held.minus(kept);
            if !taken.is_empty()
                && !self
                    .channel_permissions(&cx.author, *channel, cx.time)
                    .contains(taken)
            {
                return Err(EntryError::NotPermitted);
            }
        }
        let card = match &c.card {
            Some(signed) => {
                let card = open_card(signed)?;
                if card.identity.current_key() != bot {
                    return Err(EntryError::Invalid("the card is for another identity"));
                }
                Some(card)
            }
            None => None,
        };
        if card.is_none() && grants == before.grants {
            return Err(EntryError::Invalid("the change changes nothing"));
        }
        let record = self
            .members
            .get_mut(&bot)
            .and_then(|m| m.bot.as_mut())
            .expect("checked above");
        record.grants = grants;
        if let Some(card) = card {
            record.name = card.name;
            record.command_key = card.command_key;
            record.commands = card.commands;
        }
        Ok(Effect::MemberChanged(bot))
    }

    pub(super) fn remove_bot(
        &mut self,
        cx: &Context,
        c: pb::RemoveBot,
    ) -> Result<Effect, EntryError> {
        let bot = key(&c.bot)?;
        // Removing needs only Manage Server: a bot added while bots were
        // allowed can always be removed, whatever its grants.
        if self.is_conversation() {
            return Err(EntryError::Invalid("bots belong in communities only"));
        }
        self.require(&cx.author, Permissions::MANAGE_SERVER)?;
        if !self.is_bot(&bot) {
            return Err(EntryError::NotFound("bot"));
        }
        Ok(self.drop_member(bot, false, cx.time))
    }

    /// Takes a member out, remembering a bot's identity so it cannot join
    /// as a person.
    pub(super) fn drop_member(&mut self, member: PublicKey, banned: bool, time: u64) -> Effect {
        if let Some(m) = self.remove_member(&member, time)
            && m.bot.is_some()
        {
            self.removed_bots.insert(member);
            // Its webhooks fall back to members.
            for w in self.webhooks.values_mut() {
                if w.relay_bot == Some(member) {
                    w.relay_bot = None;
                }
            }
        }
        Effect::MemberRemoved { member, banned }
    }

    /// Forgets grants and webhooks on a channel that is gone.
    pub(super) fn drop_grants(&mut self, channel: Id) {
        for m in self.members.values_mut() {
            if let Some(bot) = m.bot.as_mut() {
                bot.grants.remove(&channel);
            }
        }
        self.webhooks.retain(|_, w| w.channel != channel);
    }
}

/// The most webhooks one channel holds, and one community.
pub const MAX_WEBHOOKS_PER_CHANNEL: usize = 10;
pub const MAX_WEBHOOKS: usize = 100;
const MAX_WEBHOOK_NAME: usize = 32;

/// An incoming webhook, by the id of the entry that created it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Webhook {
    pub channel: Id,
    pub name: String,
    /// SHA-256 of the secret token in its URL.
    pub token_hash: [u8; 32],
    /// The bot that encrypts its posts, when one is named.
    pub relay_bot: Option<PublicKey>,
    /// Who made its present URL, and so knows it.
    pub maker: PublicKey,
}

impl Community {
    /// Whether `member` may relay `webhook`'s posts at `now`: its named bot
    /// while that bot may send in the channel; otherwise any person who may
    /// send there.
    pub fn may_relay(&self, member: &PublicKey, webhook: Id, now: u64) -> bool {
        let Some(w) = self.webhooks.get(&webhook) else {
            return false;
        };
        let sends = |m: &PublicKey| {
            self.channel_permissions(m, w.channel, now)
                .contains(Permissions::SEND_MESSAGES)
        };
        match w.relay_bot.filter(|b| sends(b)) {
            Some(bot) => *member == bot,
            None => !self.is_bot(member) && sends(member),
        }
    }

    /// Whether a text `sender` sent in `channel` at `now`, marked as a
    /// post of `webhook`, is shown as the webhook's: only when `channel` is
    /// the webhook's and `sender` may relay it. A text with any other
    /// mark isn't the sender's own words either.
    pub fn relayed(&self, channel: Id, sender: &PublicKey, webhook: Id, now: u64) -> bool {
        self.webhooks
            .get(&webhook)
            .is_some_and(|w| w.channel == channel)
            && self.may_relay(sender, webhook, now)
    }

    /// The members who may relay `webhook`'s posts at `now`.
    pub fn relayers(&self, webhook: Id, now: u64) -> BTreeSet<PublicKey> {
        self.members
            .keys()
            .filter(|m| self.may_relay(m, webhook, now))
            .copied()
            .collect()
    }

    fn require_webhook_admin(
        &self,
        author: &PublicKey,
        channel: Id,
        time: u64,
    ) -> Result<(), EntryError> {
        if self.is_conversation() {
            return Err(EntryError::Invalid("webhooks belong in communities only"));
        }
        self.require(author, Permissions::MANAGE_CHANNELS)?;
        if !self
            .channel_permissions(author, channel, time)
            .contains(Permissions::SEND_MESSAGES)
        {
            return Err(EntryError::NotPermitted);
        }
        Ok(())
    }

    pub(super) fn create_webhook(
        &mut self,
        cx: &Context,
        c: pb::CreateWebhook,
    ) -> Result<Effect, EntryError> {
        let channel = self
            .channels
            .get(&c.channel)
            .ok_or(EntryError::NotFound("channel"))?;
        if channel.kind != ChannelKind::Text {
            return Err(EntryError::Invalid("webhooks post in text channels only"));
        }
        self.require_webhook_admin(&cx.author, c.channel, cx.time)?;
        check_text(&c.name, 1, MAX_WEBHOOK_NAME, "webhook name")?;
        let token_hash = token_hash(&c.token_hash)?;
        let relay_bot = if c.relay_bot.is_empty() {
            None
        } else {
            let bot = key(&c.relay_bot)?;
            if !self
                .bot(&bot)
                .and_then(|b| b.grants.get(&c.channel))
                .is_some_and(|p| p.contains(Permissions::SEND_MESSAGES))
            {
                return Err(EntryError::Invalid(
                    "a webhook's bot must be one that may send in its channel",
                ));
            }
            Some(bot)
        };
        if self.webhooks.len() >= MAX_WEBHOOKS {
            return Err(EntryError::Limit("webhooks"));
        }
        if self
            .webhooks
            .values()
            .filter(|w| w.channel == c.channel)
            .count()
            >= MAX_WEBHOOKS_PER_CHANNEL
        {
            return Err(EntryError::Limit("webhooks in this channel"));
        }
        self.webhooks.insert(
            cx.sequence,
            Webhook {
                channel: c.channel,
                name: c.name,
                token_hash,
                relay_bot,
                maker: cx.author,
            },
        );
        Ok(Effect::None)
    }

    pub(super) fn rotate_webhook(
        &mut self,
        cx: &Context,
        c: pb::RotateWebhook,
    ) -> Result<Effect, EntryError> {
        let channel = self
            .webhooks
            .get(&c.webhook)
            .ok_or(EntryError::NotFound("webhook"))?
            .channel;
        self.require_webhook_admin(&cx.author, channel, cx.time)?;
        let hash = token_hash(&c.token_hash)?;
        let webhook = self.webhooks.get_mut(&c.webhook).expect("found above");
        if webhook.token_hash == hash {
            return Err(EntryError::Invalid("the change changes nothing"));
        }
        webhook.token_hash = hash;
        webhook.maker = cx.author;
        Ok(Effect::None)
    }

    pub(super) fn delete_webhook(
        &mut self,
        cx: &Context,
        c: pb::DeleteWebhook,
    ) -> Result<Effect, EntryError> {
        self.require(&cx.author, Permissions::MANAGE_CHANNELS)?;
        self.webhooks
            .remove(&c.webhook)
            .ok_or(EntryError::NotFound("webhook"))?;
        Ok(Effect::None)
    }
}

/// The hash of a webhook's URL token, as `CreateWebhook` and
/// `RotateWebhook` carry it.
pub fn hash_token(token: &[u8]) -> [u8; 32] {
    use sha2::Digest;
    sha2::Sha256::digest(token).into()
}

fn token_hash(bytes: &[u8]) -> Result<[u8; 32], EntryError> {
    bytes
        .try_into()
        .map_err(|_| EntryError::Invalid("a webhook's token hash is 32 bytes"))
}
