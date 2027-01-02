//! The audit log as sentences: who did what, to whom, why and for how
//! long.
//!
//! An entry says what is so from then on, and names what it changes by
//! number, so the log is read from its start, keeping what each thing was
//! called and allowed at the time. It was verified as it was applied, so
//! entries are only decoded here.

use crate::manage::bot_of_card;
use moose_core::community::{EVERYONE, Hash, MESSAGE_TIMER, decode_entry, invite_named};
use moose_core::names::{Field, NamesKeys, show};
use moose_core::permissions::Permissions;
use moose_proto::Message as _;
use moose_proto::v1::community_entry::Change;
use moose_proto::v1::{self as pb, Signed, set_overwrite};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap, VecDeque};

/// What is asked for: the newest `limit` entries that match.
pub struct Query {
    /// A member, hex: what they did and what was done to them. Without one,
    /// what concerns anyone.
    pub person: Option<String>,
    /// One of the kinds of [`read`]; none is all but "devices".
    pub kind: Option<String>,
    pub limit: usize,
}

/// What a sentence is put together from, which the app writes out.
enum Part {
    Text(String),
    /// Something's name, as it was then.
    Name(String),
    Member(Vec<u8>),
    Permissions(u64),
    /// Unix seconds.
    Until(u64),
    Seconds(u64),
}
use Part::{Member, Name, Text};

fn say(text: &str) -> Part {
    Text(text.to_owned())
}

/// What the log says up to some entry, as far as a sentence needs it.
#[derive(Default)]
struct Then {
    /// Channels (a text channel's with its #), categories, roles and
    /// webhooks, by the entry that made each.
    named: HashMap<u64, String>,
    text_channels: BTreeSet<u64>,
    category_of: HashMap<u64, u64>,
    role_permissions: HashMap<u64, u64>,
    roles_of: HashMap<Vec<u8>, BTreeSet<u64>>,
    /// Allowed and denied, by the channel's or category's entry and who.
    overwrites: HashMap<(u64, Who), (u64, u64)>,
    invites: HashMap<[u8; 32], Vec<u8>>,
    /// What everybody was called last.
    called: HashMap<Vec<u8>, String>,
    /// When each entry was made.
    made: HashMap<u64, u64>,
    /// What is said in place of everything about a channel or category that
    /// the reader can't see, or that was deleted before they could.
    hidden: HashMap<u64, &'static str>,
    channel_of_webhook: HashMap<u64, u64>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Who {
    Role(u64),
    Member(Vec<u8>),
}

impl Then {
    fn name(&self, id: u64, gone: &str) -> Part {
        if let Some(words) = self.hidden.get(&id) {
            return say(words);
        }
        self.named
            .get(&id)
            .map_or_else(|| Text(gone.to_owned()), |n| Name(n.clone()))
    }

    fn who(&self, who: &Who) -> Part {
        match who {
            Who::Role(EVERYONE) => say("@everyone"),
            Who::Role(role) => self.name(*role, "a role"),
            Who::Member(member) => Member(member.clone()),
        }
    }

    fn name_channel(&mut self, id: u64, name: String) {
        let sign = if self.text_channels.contains(&id) {
            "#"
        } else {
            ""
        };
        self.named.insert(id, format!("{sign}{name}"));
    }
}

/// What the log's channels and categories are to the reader: whether they see
/// each, or `None` for one deleted since.
pub type Sees<'a> = &'a dyn Fn(u64) -> Option<bool>;

/// The channels and categories of which the reader is told only that they
/// changed. Of one deleted since they are told as far as a name of it came
/// here while they saw it.
fn hidden(log: &[Signed], keys: &NamesKeys, sees: Sees<'_>) -> HashMap<u64, &'static str> {
    let (mut made, mut read) = (HashMap::new(), BTreeSet::new());
    for entry in log.iter().filter_map(|signed| decode_entry(&signed.body)) {
        let (place, hash, words) = match &entry.change {
            Some(Change::CreateChannel(c)) => (entry.sequence, &c.name_hash, CHANNEL_WORDS),
            Some(Change::CreateCategory(c)) => (entry.sequence, &c.name_hash, CATEGORY_WORDS),
            Some(Change::EditChannel(c)) if c.name.is_some() => {
                let Some(hash) = &c.name_hash else { continue };
                (c.channel, hash, CHANNEL_WORDS)
            }
            Some(Change::EditCategory(c)) if c.name.is_some() => {
                let Some(hash) = &c.name_hash else { continue };
                (c.category, hash, CATEGORY_WORDS)
            }
            _ => continue,
        };
        if place == entry.sequence {
            made.insert(place, words);
        }
        let held = |hash| keys.sealed_at(place, &hash).is_some();
        if hash.is_empty() || Hash::try_from(hash.as_slice()).is_ok_and(held) {
            read.insert(place);
        }
    }
    let words = made.into_iter().filter_map(|(place, (unseen, gone))| {
        let words = match sees(place) {
            Some(true) => return None,
            Some(false) => unseen,
            None if read.contains(&place) => return None,
            None => gone,
        };
        Some((place, words))
    });
    words.collect()
}

const CHANNEL_WORDS: (&str, &str) = ("a channel you can't see", "a channel that is gone now");
const CATEGORY_WORDS: (&str, &str) = ("a category you can't see", "a category that is gone now");

/// The channel or category that `change`, made by entry `sequence`, is about.
fn place_of(then: &Then, sequence: u64, change: &Change) -> Option<u64> {
    use set_overwrite::Target::{Category, Channel};
    let of_webhook = |webhook| then.channel_of_webhook.get(webhook).copied();
    match change {
        Change::CreateChannel(_) | Change::CreateCategory(_) => Some(sequence),
        Change::EditChannel(c) => Some(c.channel),
        Change::DeleteChannel(c) => Some(c.channel),
        Change::EditCategory(c) => Some(c.category),
        Change::DeleteCategory(c) => Some(c.category),
        Change::SetOverwrite(c) => match c.target {
            Some(Channel(id) | Category(id)) => Some(id),
            None => None,
        },
        Change::DeleteMessage(c) => Some(c.channel),
        Change::CreateWebhook(c) => Some(c.channel),
        Change::RotateWebhook(c) => of_webhook(&c.webhook),
        Change::DeleteWebhook(c) => of_webhook(&c.webhook),
        _ => None,
    }
}

/// An entry's kind, what it says after its author's name, whom it is
/// about, and the reason given.
struct Line {
    kind: &'static str,
    parts: Vec<Part>,
    target: Option<Vec<u8>>,
    reason: String,
}

fn line(kind: &'static str, parts: Vec<Part>) -> Line {
    Line {
        kind,
        parts,
        target: None,
        reason: String::new(),
    }
}

impl Line {
    fn about(mut self, member: &[u8]) -> Line {
        self.target = Some(member.to_vec());
        self
    }
    fn because(mut self, reason: String) -> Line {
        self.reason = reason;
        self
    }
}

/// Puts several changes made by one entry into one sentence.
fn all_of(said: Vec<Vec<Part>>, nothing: Vec<Part>) -> Vec<Part> {
    let count = said.len();
    if count == 0 {
        return nothing;
    }
    let mut parts = Vec::new();
    for (i, mut one) in said.into_iter().enumerate() {
        if i > 0 {
            parts.push(say(if i + 1 == count { " and " } else { ", " }));
        }
        parts.append(&mut one);
    }
    parts
}

fn hex(bytes: &[u8]) -> String {
    crate::hex_of(bytes)
}

/// The log's entries that match `query`, newest first, and whether more
/// do: `{entries: [{sequence, author, time, kind, parts, removed?,
/// reason?}], more}`. `removed` is whom it took out, without a ban
/// (hex).
/// `kind` is "people", "channels", "roles", "messages",
/// "community" or "devices"; a part is a string, or `{name}`, `{member}`
/// (hex), `{permissions}`, `{until}` or `{seconds}`.
///
/// Of a channel or category the reader doesn't see (`sees`) a line says only
/// that it changed, by whom and when.
pub fn read(log: &[Signed], keys: &NamesKeys, sees: Sees<'_>, query: &Query) -> Value {
    let mut then = Then {
        hidden: hidden(log, keys, sees),
        ..Then::default()
    };
    let mut found: VecDeque<Value> = VecDeque::new();
    let mut more = false;
    for signed in log {
        let Some(entry) = decode_entry(&signed.body) else {
            continue;
        };
        let Some(change) = entry.change else { continue };
        let names_key = entry.names_key.is_some();
        then.made.insert(entry.sequence, entry.created_at);
        let removed = match &change {
            Change::Kick(c) => Some(hex(&c.member)),
            _ => None,
        };
        // One written again only for the key it names.
        let again = match &change {
            Change::SetNickname(c) => {
                let name = show(keys, Field::Nickname, &c.nickname, &c.sealed_nickname);
                let before = then.called.insert(c.member.clone(), name.clone());
                names_key && c.member == entry.author && before.unwrap_or_default() == name
            }
            Change::Join(pb::Join {
                sealed_name: sealed,
                ..
            })
            | Change::Found(pb::Found {
                sealed_own_name: sealed,
                ..
            }) => {
                let name = show(keys, Field::Nickname, "", sealed);
                then.called.insert(entry.author.clone(), name);
                false
            }
            _ => false,
        };
        let place = place_of(&then, entry.sequence, &change);
        let hidden = place.and_then(|place| then.hidden.get(&place).copied());
        let mut line = describe(
            &mut then,
            keys,
            &entry.author,
            entry.sequence,
            entry.created_at,
            change,
        );
        if let Some(words) = hidden {
            line = self::line("channels", vec![say("changed "), say(words)]);
        }
        if again {
            line.parts = vec![say("made a new key for names")];
        } else if names_key {
            line.parts.push(say(", with a new key for names"));
        }
        let asked = match &query.kind {
            Some(kind) => kind == line.kind,
            None => line.kind != "devices",
        };
        let theirs = query.person.as_ref().is_none_or(|person| {
            let is = |key: &[u8]| hex(key) == *person;
            is(&entry.author) || line.target.as_deref().is_some_and(is)
        });
        if !asked || !theirs {
            continue;
        }
        found.push_front(json!({
            "sequence": entry.sequence,
            "author": hex(&entry.author),
            "time": entry.created_at,
            "kind": line.kind,
            "parts": line.parts.into_iter().map(|p| match p {
                Text(t) => json!(t),
                Name(n) => json!({"name": n}),
                Member(m) => json!({"member": hex(&m)}),
                Part::Permissions(p) => json!({"permissions": p}),
                Part::Until(t) => json!({"until": t}),
                Part::Seconds(s) => json!({"seconds": s}),
            }).collect::<Vec<_>>(),
            "removed": removed,
            "reason": (!line.reason.is_empty()).then_some(line.reason),
        }));
        if found.len() > query.limit {
            found.pop_back();
            more = true;
        }
    }
    json!({"entries": found, "more": more})
}

/// A message timer's length in words: "7 days", or in hours where it is no
/// whole number of days.
fn lasting(seconds: u32) -> String {
    let (count, unit) = match seconds {
        s if s % 86_400 == 0 => (s / 86_400, "day"),
        s => (s.div_ceil(3_600), "hour"),
    };
    format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
}

#[allow(clippy::too_many_lines)] // one arm for each kind of entry
/// What the steps of an account that `author` put into the log change.
fn account_changed(author: &[u8], account: &pb::Account) -> Vec<Part> {
    let steps = account.steps.iter();
    let steps: Vec<_> = steps
        .filter_map(|step| pb::AccountStep::decode(step.body.as_slice()).ok())
        .collect();
    let any = |is: fn(&pb::AccountStep) -> bool| steps.iter().any(is);
    let changes = [
        (any(|s| !s.add.is_empty()), "a device added"),
        (any(|s| !s.remove.is_empty()), "a device taken off"),
        (any(|s| s.password.is_some()), "a new password"),
        (any(|s| s.recovery.is_some()), "a new recovery key"),
    ];
    let changes = changes.iter().filter(|(is, _)| *is).map(|(_, what)| *what);
    let changes = changes.collect::<Vec<_>>().join(", ");
    match account.account == author {
        true => vec![say(&format!("changed their account: {changes}"))],
        false => vec![
            say("passed on how the account of "),
            Member(account.account.clone()),
            say(&format!(" changed: {changes}")),
        ],
    }
}

fn describe(
    then: &mut Then,
    keys: &NamesKeys,
    author: &[u8],
    sequence: u64,
    time: u64,
    change: Change,
) -> Line {
    let text = |field, plain: &str, sealed: &[u8]| show(keys, field, plain, sealed);
    let text_at = |field, plain: &str, place, hash: &[u8]| {
        keys.show_at(field, plain, place, Hash::try_from(hash).ok().as_ref())
    };
    match change {
        Change::Found(c) => {
            if let Some(everyone) = c.everyone {
                then.role_permissions.insert(0, everyone);
            }
            line("community", vec![say("made the community")])
        }
        Change::SetCommunity(c) => {
            let mut said = Vec::new();
            let otherwise = "changed how the community works";
            if let Some(name) = &c.name {
                let name = text(
                    Field::CommunityName,
                    name,
                    &c.sealed_name.unwrap_or_default(),
                );
                said.push(vec![say("named the community "), Name(name)]);
            }
            if c.icon.is_some() {
                said.push(vec![say("changed the community's picture")]);
            }
            match c.join_policy {
                Some(p) if p == pb::JoinPolicy::Open as i32 => {
                    said.push(vec![say("let anyone join without an invite")]);
                }
                Some(_) => said.push(vec![say("made joining need an invite")]),
                None => {}
            }
            match c.retention_days {
                Some(0) => said.push(vec![say("set messages to be kept for good")]),
                Some(days) => said.push(vec![Text(format!(
                    "set messages to be deleted after {days} days"
                ))]),
                None => {}
            }
            match c.message_timer_seconds {
                Some(0) => said.push(vec![say("turned off disappearing messages")]),
                Some(seconds) if MESSAGE_TIMER.contains(&seconds) => {
                    said.push(vec![Text(format!(
                        "set messages to disappear after {}",
                        lasting(seconds)
                    ))]);
                }
                // It doesn't count.
                _ => {}
            }
            match c.verification_level {
                Some(l) if l == pb::VerificationLevel::Approval as i32 => {
                    said.push(vec![say("made new members need approval to write")]);
                }
                Some(l) if l == pb::VerificationLevel::Wait as i32 => {
                    said.push(vec![say("made new members wait 10 minutes to write")]);
                }
                Some(_) => said.push(vec![say("let new members write at once")]),
                None => {}
            }
            if let Some(sealed) = &c.sealed_automod {
                said.push(match moose_core::names::open_automod(keys, sealed) {
                    None => vec![say("changed the message rules")],
                    Some(rules) if rules.is_empty() => vec![say("took away all message rules")],
                    Some(rules) => {
                        let names: Vec<_> = rules.iter().map(|r| r.name.as_str()).collect();
                        vec![say("set the message rules to "), Name(names.join(", "))]
                    }
                });
            }
            if let Some(to) = c.offer_to.as_ref().filter(|to| !to.is_empty()) {
                said.push(vec![
                    say("offered to hand the community over to "),
                    Member(to.clone()),
                ]);
            } else if c.offer_to.is_some() {
                said.push(vec![say("took back the offer to hand the community over")]);
            }
            let all = line("community", all_of(said, vec![say(otherwise)]));
            match &c.offer_to {
                Some(to) if !to.is_empty() => all.about(to),
                _ => all,
            }
        }
        Change::TakeOver(c) => line(
            "community",
            vec![say("became the owner in place of "), Member(c.from.clone())],
        )
        .about(&c.from),
        Change::Deputy(c) if c.member.is_empty() => {
            line("community", vec![say("named no deputy any more")])
        }
        Change::Deputy(c) => line(
            "community",
            vec![say("made "), Member(c.member.clone()), say(" their deputy")],
        )
        .about(&c.member),
        Change::NewAddress(c) if c.address.is_empty() => line(
            "community",
            vec![say("said that the server stays where it is")],
        ),
        Change::NewAddress(c) => line(
            "community",
            vec![say(&format!("said that the server moves to {}", c.address))],
        ),
        Change::NewBeginning(c)
            if { c.owner_since.as_ref() }.is_some_and(|s| s.taken.is_none()) =>
        {
            line(
                "community",
                vec![say(
                    "became the owner's deputy again, as they were before the server was put back to an older state",
                )],
            )
        }
        Change::NewBeginning(c) if c.owner_since.is_some() => line(
            "community",
            vec![say(
                "became the owner, as the community was handed to them before the server was put back to an older state",
            )],
        ),
        Change::NewBeginning(c) => {
            let after = say(" after the server was put back to an older state");
            line(
                "community",
                match then.made.get(&c.parted_sequence) {
                    Some(made) => vec![say("started over from "), Part::Until(*made), after],
                    None => vec![say("started over"), after],
                },
            )
        }
        Change::CreateCategory(c) => {
            let name = text_at(Field::CategoryName, &c.name, sequence, &c.name_hash);
            then.named.insert(sequence, name.clone());
            line("channels", vec![say("made the category "), Name(name)])
        }
        Change::EditCategory(c) => {
            let was = then.name(c.category, "a category");
            match c.name {
                Some(name) => {
                    let hash = c.name_hash.unwrap_or_default();
                    let name = text_at(Field::CategoryName, &name, c.category, &hash);
                    then.named.insert(c.category, name.clone());
                    line(
                        "channels",
                        vec![say("renamed the category "), was, say(" to "), Name(name)],
                    )
                }
                None => line(
                    "channels",
                    vec![say("moved the category "), was, say(" in the list")],
                ),
            }
        }
        Change::DeleteCategory(c) => {
            let was = then.name(c.category, "a category");
            then.category_of.retain(|_, of| *of != c.category);
            line("channels", vec![say("deleted the category "), was])
        }
        Change::CreateChannel(c) => {
            let voice = c.kind == pb::ChannelKind::Voice as i32;
            if !voice {
                then.text_channels.insert(sequence);
            }
            if c.category != 0 {
                then.category_of.insert(sequence, c.category);
            }
            let name = text_at(Field::ChannelName, &c.name, sequence, &c.name_hash);
            then.name_channel(sequence, name);
            let kind = match (voice, c.forum, c.library) {
                (true, ..) => "made the voice channel ",
                (_, true, _) => "made the forum ",
                (_, _, true) => "made the library ",
                _ => "made the channel ",
            };
            line("channels", vec![say(kind), then.name(sequence, "")])
        }
        Change::EditChannel(c) => {
            let was = then.name(c.channel, "a channel");
            let mut said = Vec::new();
            if let Some(name) = &c.name {
                let hash = c.name_hash.unwrap_or_default();
                let name = text_at(Field::ChannelName, name, c.channel, &hash);
                then.name_channel(c.channel, name);
                said.push(vec![
                    say("renamed it to "),
                    then.name(c.channel, "a channel"),
                ]);
            }
            if let Some(topic) = &c.topic {
                let hash = c.topic_hash.unwrap_or_default();
                let topic = text_at(Field::ChannelTopic, topic, c.channel, &hash);
                said.push(if topic.is_empty() {
                    vec![say("took away its topic")]
                } else {
                    vec![say("set its topic to "), Name(topic)]
                });
            }
            if let Some(seconds) = c.slowmode_seconds {
                said.push(if seconds == 0 {
                    vec![say("turned off slow mode")]
                } else {
                    vec![say("set slow mode to "), Part::Seconds(seconds.into())]
                });
            }
            // Of an earlier version's entry, which changes nothing now.
            if c.signed_until.is_some() {
                said.push(vec![say("asked for signed sending, or ended it")]);
            }
            match c.category {
                Some(0) => {
                    then.category_of.remove(&c.channel);
                    said.push(vec![say("moved it out of its category")]);
                }
                Some(category) => {
                    then.category_of.insert(c.channel, category);
                    said.push(vec![
                        say(match then.hidden.contains_key(&category) {
                            true => "moved it to ",
                            false => "moved it to the category ",
                        }),
                        then.name(category, "a category"),
                    ]);
                }
                None => {}
            }
            match c.synced_with_category {
                Some(true) => said.push(vec![say("gave it its category's permissions")]),
                Some(false) => said.push(vec![say("gave it permissions of its own")]),
                None => {}
            }
            let tags_alone = c.tags.is_some() && said.is_empty();
            if c.tags.is_some() && !tags_alone {
                said.push(vec![say("changed its tags")]);
            }
            if c.position.is_some() && said.is_empty() && !tags_alone {
                said.push(vec![say("moved it in the list")]);
            }
            let parts = if tags_alone {
                vec![say("changed the tags of "), was]
            } else {
                let mut parts = vec![say("changed "), was, say(": ")];
                parts.append(&mut all_of(said, vec![say("nothing")]));
                parts
            };
            line("channels", parts)
        }
        Change::DeleteChannel(c) => line(
            "channels",
            vec![
                say("deleted the channel "),
                then.name(c.channel, "a channel"),
            ],
        ),
        Change::CreateRole(c) => {
            let name = text(Field::RoleName, &c.name, &c.sealed_name);
            then.named.insert(sequence, name.clone());
            then.role_permissions.insert(sequence, c.permissions);
            let mut parts = vec![say("made the role "), Name(name)];
            if c.permissions != 0 {
                parts.push(say(" with "));
                parts.push(Part::Permissions(c.permissions));
            }
            line("roles", parts)
        }
        Change::EditRole(c) => {
            let was = then.who(&Who::Role(c.role));
            let mut said = Vec::new();
            if let Some(name) = &c.name {
                let sealed = c.sealed_name.unwrap_or_default();
                let name = text(Field::RoleName, name, &sealed);
                if then.named.insert(c.role, name.clone()).as_ref() != Some(&name) {
                    said.push(vec![say("renamed it to "), Name(name)]);
                }
            }
            if let Some(after) = c.permissions {
                // Older communities don't say what @everyone starts with.
                let before = then
                    .role_permissions
                    .insert(c.role, after)
                    .unwrap_or(Permissions::EVERYONE_DEFAULT.0);
                for (words, bits) in [
                    ("allowed ", after & !before),
                    ("took away ", before & !after),
                ] {
                    if bits != 0 {
                        said.push(vec![say(words), Part::Permissions(bits)]);
                    }
                }
            }
            if c.color.is_some() && said.is_empty() {
                said.push(vec![say("changed its colour")]);
            }
            match c.hoist {
                Some(true) => said.push(vec![say("showed its members separately")]),
                Some(false) => said.push(vec![say("showed its members among the others")]),
                None => {}
            }
            match c.mentionable {
                Some(true) => said.push(vec![say("let anyone @mention it")]),
                Some(false) => said.push(vec![say("stopped members @mentioning it")]),
                None => {}
            }
            let mut parts = vec![say("changed the role "), was, say(": ")];
            parts.append(&mut all_of(said, vec![say("nothing")]));
            line("roles", parts)
        }
        Change::DeleteRole(c) => {
            for roles in then.roles_of.values_mut() {
                roles.remove(&c.role);
            }
            then.overwrites
                .retain(|(_, who), _| *who != Who::Role(c.role));
            line(
                "roles",
                vec![say("deleted the role "), then.name(c.role, "a role")],
            )
        }
        Change::MoveRole(c) => line(
            "roles",
            vec![
                say("moved the role "),
                then.name(c.role, "a role"),
                say(" in the order of roles"),
            ],
        ),
        Change::SetMemberRoles(c) => {
            let after: BTreeSet<u64> = c.roles.iter().copied().collect();
            let before = then
                .roles_of
                .insert(c.member.clone(), after.clone())
                .unwrap_or_default();
            let listed = |roles: Vec<u64>| {
                let many = roles.len() > 1;
                let said = roles
                    .into_iter()
                    .map(|r| vec![then.name(r, "a role")])
                    .collect();
                let mut parts = vec![say(if many { " the roles " } else { " the role " })];
                parts.append(&mut all_of(said, vec![]));
                parts
            };
            let mut said = Vec::new();
            let given: Vec<u64> = after.difference(&before).copied().collect();
            if !given.is_empty() {
                let mut parts = vec![say("gave "), Member(c.member.clone())];
                parts.append(&mut listed(given));
                said.push(parts);
            }
            let taken: Vec<u64> = before.difference(&after).copied().collect();
            if !taken.is_empty() {
                let mut parts = vec![say("took from "), Member(c.member.clone())];
                parts.append(&mut listed(taken));
                said.push(parts);
            }
            let nothing = vec![say("set the roles of "), Member(c.member.clone())];
            line("roles", all_of(said, nothing)).about(&c.member)
        }
        Change::SetOverwrite(c) => {
            let place = match c.target {
                Some(set_overwrite::Target::Channel(id) | set_overwrite::Target::Category(id)) => {
                    id
                }
                None => 0,
            };
            let who = match c.subject {
                Some(set_overwrite::Subject::Member(m)) => Who::Member(m),
                Some(set_overwrite::Subject::Role(r)) => Who::Role(r),
                None => Who::Role(EVERYONE),
            };
            let (allowed, denied) = then
                .overwrites
                .insert((place, who.clone()), (c.allow, c.deny))
                .unwrap_or_default();
            let mut said = Vec::new();
            for (words, bits) in [
                ("allowed ", c.allow & !allowed),
                ("denied ", c.deny & !denied),
                (
                    "went back to their roles for ",
                    (allowed | denied) & !(c.allow | c.deny),
                ),
            ] {
                if bits != 0 {
                    said.push(vec![say(words), Part::Permissions(bits)]);
                }
            }
            let mut parts = vec![
                say("in "),
                then.name(place, "a channel"),
                say(", for "),
                then.who(&who),
                say(": "),
            ];
            parts.append(&mut all_of(said, vec![say("changed nothing")]));
            let said = line("channels", parts);
            match who {
                Who::Member(member) => said.about(&member),
                Who::Role(_) => said,
            }
        }
        Change::CreateInvite(c) => {
            if let Ok(hash) = c.code_hash.as_slice().try_into() {
                then.invites.insert(hash, author.to_vec());
            }
            if !c.invitee.is_empty() {
                let parts = vec![say("invited "), Member(c.invitee.clone())];
                return line("people", parts).about(&c.invitee);
            }
            let mut parts = vec![say("made an invite link")];
            match c.max_uses {
                0 => {}
                1 => parts.push(say(" for 1 person")),
                n => parts.push(Text(format!(" for {n} people"))),
            }
            if c.expires_at != 0 {
                parts.push(say(" that works for "));
                parts.push(Part::Seconds(c.expires_at.saturating_sub(time)));
            }
            line("people", parts)
        }
        Change::RevokeInvite(c) => {
            let hash: Result<[u8; 32], _> = c.code_hash.as_slice().try_into();
            let maker = hash.ok().and_then(|h| then.invites.get(&h));
            line(
                "people",
                match maker {
                    Some(m) if m != author => {
                        vec![say("cancelled an invite link by "), Member(m.clone())]
                    }
                    _ => vec![say("cancelled their invite link")],
                },
            )
        }
        Change::Join(c) => {
            let maker = invite_named(&c)
                .ok()
                .flatten()
                .and_then(|invite| then.invites.get(&invite));
            line(
                "people",
                match maker {
                    Some(m) => vec![say("joined by an invite from "), Member(m.clone())],
                    None => vec![say("joined")],
                },
            )
        }
        Change::Leave(_) => {
            then.roles_of.remove(author);
            line("people", vec![say("left")])
        }
        Change::Kick(c) => {
            then.roles_of.remove(&c.member);
            let reason = text_at(Field::Reason, &c.reason, sequence, &c.reason_hash);
            line("people", vec![say("removed "), Member(c.member.clone())])
                .about(&c.member)
                .because(reason)
        }
        Change::Ban(c) => {
            then.roles_of.remove(&c.member);
            let reason = text_at(Field::BanReason, &c.reason, sequence, &c.reason_hash);
            let mut said = vec![say("banned "), Member(c.member.clone())];
            if c.suspend {
                said.push(say(" and suspended their account"));
            }
            line("people", said).about(&c.member).because(reason)
        }
        Change::Unban(c) => {
            line("people", vec![say("unbanned "), Member(c.member.clone())]).about(&c.member)
        }
        Change::Timeout(c) => {
            let who = Member(c.member.clone());
            // An approval carries a past time; one that doesn't is a time-out.
            let parts = if c.approve && c.until <= time {
                vec![say("approved "), who]
            } else if c.until <= time {
                vec![say("ended the time-out of "), who]
            } else {
                vec![
                    say("timed out "),
                    who,
                    say(" for "),
                    Part::Seconds(c.until - time),
                    say(", until "),
                    Part::Until(c.until),
                ]
            };
            let reason = text_at(Field::Reason, &c.reason, sequence, &c.reason_hash);
            line("people", parts).about(&c.member).because(reason)
        }
        Change::SetNickname(c) => {
            let name = text(Field::Nickname, &c.nickname, &c.sealed_nickname);
            let own = c.member == author;
            let mut parts = match (own, name.is_empty()) {
                (true, true) => vec![say("took away their name")],
                (true, false) => vec![say("changed their name to ")],
                (false, true) => vec![say("took away the name of "), Member(c.member.clone())],
                (false, false) => vec![
                    say("changed the name of "),
                    Member(c.member.clone()),
                    say(" to "),
                ],
            };
            if !name.is_empty() {
                parts.push(Name(name));
            }
            line("people", parts).about(&c.member)
        }
        Change::DeleteMessage(c) => line(
            "messages",
            vec![
                say("deleted a message in "),
                then.name(c.channel, "a channel"),
            ],
        ),
        Change::AddBot(c) => {
            let bot = bot_of_card(c.card.as_ref()).unwrap_or_default();
            line(
                "community",
                vec![say("added the bot "), Member(bot.clone())],
            )
            .about(&bot)
        }
        Change::EditBot(c) => line(
            "community",
            vec![
                say("changed which channels the bot "),
                Member(c.bot.clone()),
                say(" may use"),
            ],
        )
        .about(&c.bot),
        Change::RemoveBot(c) => line(
            "community",
            vec![say("removed the bot "), Member(c.bot.clone())],
        )
        .about(&c.bot),
        Change::CreateWebhook(c) => {
            then.named.insert(sequence, c.name.clone());
            then.channel_of_webhook.insert(sequence, c.channel);
            line(
                "community",
                vec![
                    say("made the webhook "),
                    Name(c.name),
                    say(" for "),
                    then.name(c.channel, "a channel"),
                ],
            )
        }
        Change::RotateWebhook(c) => line(
            "community",
            vec![
                say("made a new URL for the webhook "),
                then.name(c.webhook, "a webhook"),
            ],
        ),
        Change::DeleteWebhook(c) => line(
            "community",
            vec![
                say("deleted the webhook "),
                then.name(c.webhook, "a webhook"),
            ],
        ),
        Change::Account(c) => line("devices", account_changed(author, &c)).about(&c.account),
        Change::MaskDevices(_) => line("devices", vec![say("changed their devices")]),
        // No log takes one.
        Change::HubMove(_) | Change::ReplicaSet(_) | Change::LostBranch(_) => {
            line("community", vec![say("changed the community's server")])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use moose_proto::v1::CommunityEntry;

    const ANA: [u8; 32] = [1; 32];
    const BEN: [u8; 32] = [2; 32];

    /// Each entry as "kind: sentence (reason)", newest first.
    fn sentences(changes: Vec<([u8; 32], Change)>, query: &Query) -> Vec<String> {
        sentences_seen(changes, &|_| Some(true), query)
    }

    fn sentences_seen(
        changes: Vec<([u8; 32], Change)>,
        sees: Sees<'_>,
        query: &Query,
    ) -> Vec<String> {
        let log: Vec<Signed> = (0..)
            .zip(changes)
            .map(|(sequence, (author, change))| Signed {
                body: CommunityEntry {
                    sequence,
                    author: author.to_vec(),
                    created_at: 1000,
                    change: Some(change),
                    ..Default::default()
                }
                .encode_to_vec(),
                ..Default::default()
            })
            .collect();
        let read = read(&log, &NamesKeys::default(), sees, query);
        let entries = read["entries"].as_array().unwrap().iter();
        entries
            .map(|e| {
                let parts = e["parts"].as_array().unwrap().iter().map(|p| match p {
                    Value::String(s) => s.clone(),
                    other => other
                        .as_object()
                        .unwrap()
                        .values()
                        .next()
                        .unwrap()
                        .to_string(),
                });
                let reason = e["reason"].as_str().map(|r| format!(" ({r})"));
                let words = parts.collect::<String>();
                let words = words.replace(&hex(&BEN), "Ben").replace('"', "");
                format!(
                    "{}: {words}{}",
                    e["kind"].as_str().unwrap(),
                    reason.unwrap_or_default()
                )
            })
            .collect()
    }

    #[test]
    fn the_log_says_what_was_done_to_what_by_the_names_of_that_time() {
        let view = Permissions::VIEW_CHANNEL.0;
        let channel = |name: &str| pb::CreateChannel {
            name: name.into(),
            ..Default::default()
        };
        let timeout = |until, approve| pb::Timeout {
            member: BEN.to_vec(),
            until,
            approve,
            reason: "spam".into(),
            ..Default::default()
        };
        let roles = |roles: &[u64]| pb::SetMemberRoles {
            member: BEN.to_vec(),
            roles: roles.to_vec(),
        };
        let role = |name: &str| pb::CreateRole {
            name: name.into(),
            ..Default::default()
        };
        let changes: Vec<([u8; 32], Change)> = vec![
            (ANA, Change::CreateChannel(channel("plans"))),
            (ANA, Change::CreateRole(role("Helpers"))),
            (ANA, Change::CreateRole(role("Guests"))),
            (ANA, Change::SetMemberRoles(roles(&[1]))),
            (ANA, Change::SetMemberRoles(roles(&[2]))),
            (
                ANA,
                Change::SetOverwrite(pb::SetOverwrite {
                    target: Some(set_overwrite::Target::Channel(0)),
                    subject: Some(set_overwrite::Subject::Role(1)),
                    allow: view,
                    deny: 0,
                }),
            ),
            (
                ANA,
                Change::EditChannel(pb::EditChannel {
                    channel: 0,
                    name: Some("ideas".into()),
                    slowmode_seconds: Some(60),
                    ..Default::default()
                }),
            ),
            (ANA, Change::Timeout(timeout(4600, false))),
            (ANA, Change::Timeout(timeout(1, true))),
            // Marked as an approval, but it silences.
            (ANA, Change::Timeout(timeout(9000, true))),
            (
                BEN,
                Change::Account(pb::Account {
                    account: BEN.to_vec(),
                    ..Default::default()
                }),
            ),
            (BEN, Change::Leave(pb::Leave {})),
        ];
        let all = Query {
            person: None,
            kind: None,
            limit: 50,
        };
        assert_eq!(
            sentences(changes.clone(), &all),
            [
                "people: left",
                "people: timed out Ben for 8000, until 9000 (spam)",
                "people: approved Ben (spam)",
                "people: timed out Ben for 3600, until 4600 (spam)",
                "channels: changed #plans: renamed it to #ideas and set slow mode to 60",
                &format!("channels: in #plans, for Helpers: allowed {view}"),
                "roles: gave Ben the role Guests and took from Ben the role Helpers",
                "roles: gave Ben the role Helpers",
                "roles: made the role Guests",
                "roles: made the role Helpers",
                "channels: made the channel #plans",
            ]
        );
        let bens = Query {
            person: Some(hex(&BEN)),
            kind: Some("people".into()),
            limit: 1,
        };
        assert_eq!(sentences(changes, &bens), ["people: left"]);
    }

    #[test]
    fn starting_over_is_told_with_the_day_the_server_went_back_to() {
        let says = |parted_sequence, owner_since| {
            Change::NewBeginning(pb::NewBeginning {
                parted_sequence,
                owner_since,
                ..Default::default()
            })
        };
        let changes = vec![
            (ANA, Change::CreateChannel(pb::CreateChannel::default())),
            (ANA, says(0, None)),
            (ANA, says(7, None)),
            (BEN, says(0, Some(pb::OwnerSince::default()))),
            (
                BEN,
                says(
                    0,
                    Some(pb::OwnerSince {
                        taken: Some(Signed::default()),
                        ..Default::default()
                    }),
                ),
            ),
        ];
        let all = Query {
            person: None,
            kind: None,
            limit: 10,
        };
        assert_eq!(
            sentences(changes, &all)[..4],
            [
                "community: became the owner, as the community was handed to them before the server was put back to an older state",
                "community: became the owner's deputy again, as they were before the server was put back to an older state",
                "community: started over after the server was put back to an older state",
                "community: started over from 1000 after the server was put back to an older state",
            ]
        );
    }

    #[test]
    fn a_deputy_is_told_of_by_name() {
        let names = |member: Vec<u8>| Change::Deputy(pb::NameDeputy { member });
        let changes = vec![(ANA, names(BEN.to_vec())), (ANA, names(vec![]))];
        let of_ben = Query {
            person: Some(hex(&BEN)),
            kind: None,
            limit: 10,
        };
        assert_eq!(
            sentences(changes, &of_ben),
            ["community: made Ben their deputy"]
        );
    }

    #[test]
    fn a_library_and_new_tags_are_told() {
        let library = pb::CreateChannel {
            name: "downloads".into(),
            library: true,
            ..Default::default()
        };
        let forum = pb::CreateChannel {
            name: "ideas".into(),
            forum: true,
            ..Default::default()
        };
        let tags = |channel, name: Option<&str>| pb::EditChannel {
            channel,
            name: name.map(str::to_owned),
            tags: Some(pb::ForumTags::default()),
            ..Default::default()
        };
        let changes = vec![
            (ANA, Change::CreateChannel(library)),
            (ANA, Change::CreateChannel(forum)),
            (ANA, Change::EditChannel(tags(1, None))),
            (ANA, Change::EditChannel(tags(1, Some("plans")))),
        ];
        let all = Query {
            person: None,
            kind: None,
            limit: 10,
        };
        assert_eq!(
            sentences(changes, &all),
            [
                "channels: changed #ideas: renamed it to #plans and changed its tags",
                "channels: changed the tags of #ideas",
                "channels: made the forum #ideas",
                "channels: made the library #downloads",
            ]
        );
    }

    #[test]
    fn of_a_channel_the_reader_cannot_see_only_that_it_changed_is_told() {
        let category = pb::CreateCategory {
            name: "board".into(),
            ..Default::default()
        };
        let channel = |name: &str, category| pb::CreateChannel {
            name: name.into(),
            category,
            ..Default::default()
        };
        // Deleted since, and its name never came here.
        let gone = pb::CreateChannel {
            name_hash: vec![5; 32],
            ..channel("…", 0)
        };
        let overwrite = pb::SetOverwrite {
            target: Some(set_overwrite::Target::Channel(1)),
            subject: Some(set_overwrite::Subject::Member(BEN.to_vec())),
            allow: Permissions::VIEW_CHANNEL.0,
            deny: 0,
        };
        let webhook = pb::CreateWebhook {
            channel: 1,
            name: "payroll".into(),
            ..Default::default()
        };
        let renamed = pb::EditChannel {
            channel: 1,
            name: Some("firings".into()),
            topic: Some("who next".into()),
            ..Default::default()
        };
        let moved = pb::EditChannel {
            channel: 2,
            category: Some(0),
            ..Default::default()
        };
        let moved_in = pb::EditChannel {
            channel: 2,
            category: Some(3),
            ..Default::default()
        };
        let changes = vec![
            (ANA, Change::Leave(pb::Leave {})),
            (ANA, Change::CreateChannel(channel("salaries", 0))),
            (ANA, Change::CreateChannel(channel("plans", 0))),
            (ANA, Change::CreateCategory(category)),
            (ANA, Change::SetOverwrite(overwrite)),
            (ANA, Change::EditChannel(renamed)),
            (ANA, Change::CreateWebhook(webhook)),
            (ANA, Change::DeleteWebhook(pb::DeleteWebhook { webhook: 6 })),
            (ANA, Change::EditChannel(moved_in)),
            (ANA, Change::EditChannel(moved)),
            (ANA, Change::CreateChannel(gone)),
            (
                ANA,
                Change::DeleteChannel(pb::DeleteChannel { channel: 10 }),
            ),
        ];
        let sees = |place| match place {
            1 | 3 => Some(false),
            10 => None,
            _ => Some(true),
        };
        let all = |person| Query {
            person,
            kind: None,
            limit: 50,
        };
        let unseen = "channels: changed a channel you can't see";
        let gone = "channels: changed a channel that is gone now";
        assert_eq!(
            sentences_seen(changes.clone(), &sees, &all(None)),
            [
                gone,
                gone,
                "channels: changed #plans: moved it out of its category",
                "channels: changed #plans: moved it to a category you can't see",
                unseen,
                unseen,
                unseen,
                unseen,
                "channels: changed a category you can't see",
                "channels: made the channel #plans",
                unseen,
                "people: left",
            ]
        );
        // Nor is a person it was opened to found by it.
        let bens = sentences_seen(changes, &sees, &all(Some(hex(&BEN))));
        assert!(bens.is_empty(), "{bens:?}");
    }

    #[test]
    fn a_new_names_key_is_told_with_who_made_it() {
        let mut entry = CommunityEntry {
            author: ANA.to_vec(),
            change: Some(Change::Kick(pb::Kick {
                member: BEN.to_vec(),
                ..Default::default()
            })),
            ..Default::default()
        };
        let mut said = |step| {
            entry.names_key = step;
            let log = [Signed {
                body: entry.encode_to_vec(),
                ..Default::default()
            }];
            let query = Query {
                person: None,
                kind: None,
                limit: 9,
            };
            read(&log, &NamesKeys::default(), &|_| Some(true), &query)["entries"][0].take()
        };
        assert_eq!(said(None)["parts"].as_array().unwrap().len(), 2);
        let line = said(Some(pb::NamesKeyStep::default()));
        assert_eq!(line["author"], hex(&ANA));
        assert_eq!(line["parts"][2], ", with a new key for names");
    }

    #[test]
    fn a_name_written_again_for_a_names_key_is_told_as_the_key() {
        let entry = |member: &[u8], nickname: &str, key: bool| Signed {
            body: CommunityEntry {
                author: ANA.to_vec(),
                change: Some(Change::SetNickname(pb::SetNickname {
                    member: member.to_vec(),
                    nickname: nickname.into(),
                    ..Default::default()
                })),
                names_key: key.then(pb::NamesKeyStep::default),
                ..Default::default()
            }
            .encode_to_vec(),
            ..Default::default()
        };
        let log = [
            entry(&ANA, "", true),
            entry(&ANA, "Al", true),
            entry(&ANA, "Al", true),
            entry(&BEN, "Al", true),
            entry(&BEN, "Al", true),
        ];
        let query = Query {
            person: None,
            kind: None,
            limit: 9,
        };
        let told = read(&log, &NamesKeys::default(), &|_| Some(true), &query);
        let lines = told["entries"].as_array().unwrap();
        let first = |line: &Value| line["parts"][0].as_str().unwrap().to_owned();
        let said: Vec<String> = lines.iter().map(first).collect();
        let (key, own) = ("made a new key for names", "changed their name to ");
        let bens = "changed the name of ";
        // The newest first.
        assert_eq!(said, [bens, bens, key, own, key]);
        assert_eq!(lines[2]["parts"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn a_message_timer_is_told_by_its_length_unless_it_does_not_count() {
        let set = |seconds| {
            let settings = pb::SetCommunity {
                message_timer_seconds: Some(seconds),
                ..Default::default()
            };
            (ANA, Change::SetCommunity(settings))
        };
        let all = Query {
            person: None,
            kind: None,
            limit: 10,
        };
        let changes = [0, 60, 90_000, 604_800, 86_400].map(set).to_vec();
        assert_eq!(
            sentences(changes, &all),
            [
                "community: set messages to disappear after 1 day",
                "community: set messages to disappear after 7 days",
                "community: set messages to disappear after 25 hours",
                "community: changed how the community works",
                "community: turned off disappearing messages",
            ]
        );
    }
}
