//! Mentions in a text's body, as the app writes them: `<@{identity key in
//! hex}>` names a member, `<@&{role id}>` a role, and `@everyone` and
//! `@here` (whole words) their groups. The body is encrypted with the rest
//! of the message; the server learns only the wake hints made here, so it
//! can wake the devices of those named (design 0011). `@here` names who is
//! online, whose devices need no waking, so it makes no hint.

use moose_core::community::{Community, Id};
use moose_core::keys::PublicKey;
use moose_core::permissions::Permissions;
use moose_proto::v1 as pb;

/// Hints for at most this many identities and roles each, as the server
/// reads no more.
const MOST: usize = 100;

/// The wake hints `body` makes, or `None` when it mentions no one a hint
/// could wake.
pub fn wake_hints(body: &str) -> Option<pb::Wake> {
    let mut wake = pb::Wake::default();
    let mut rest = body;
    while let Some(at) = rest.find("<@") {
        rest = &rest[at + 2..];
        let Some(end) = rest.find('>') else { break };
        let inner = &rest[..end];
        if let Some(role) = inner.strip_prefix('&') {
            if let Ok(id) = role.parse::<u64>()
                && !wake.roles.contains(&id)
                && wake.roles.len() < MOST
            {
                wake.roles.push(id);
            }
        } else if let Some(key) = hex32(inner)
            && !wake.identities.contains(&key)
            && wake.identities.len() < MOST
        {
            wake.identities.push(key);
        }
    }
    wake.everyone = has_word(body, "@everyone");
    (wake.everyone || !wake.identities.is_empty() || !wake.roles.is_empty()).then_some(wake)
}

/// Whether waking all that `wake` names takes the right to mention everyone:
/// it names @everyone, or a role not everyone may mention.
pub fn needs_all(c: &Community, wake: &pb::Wake) -> bool {
    let open = |r: &Id| c.roles.get(r).is_none_or(|role| role.mentionable);
    wake.everyone || !wake.roles.iter().all(open)
}

/// Whether a message `sender` wrote in `channel` mentions `me`, by the
/// rules the server wakes by: `me` named, or a role `me` holds named that
/// is mentionable or that `sender` may mention, or `@everyone` or `@here`
/// from a sender who may mention everyone there. In a conversation any
/// mention of `me`, `@everyone` or `@here` counts. One's own message
/// mentions no one to oneself.
pub fn mentions_me(
    c: &Community,
    me: &PublicKey,
    sender: &PublicKey,
    channel: Id,
    body: &str,
    now: u64,
) -> bool {
    if sender == me {
        return false;
    }
    let here = has_word(body, "@here");
    let Some(wake) = wake_hints(body) else {
        return here && (c.is_conversation() || may_mention_everyone(c, sender, channel, now));
    };
    if wake
        .identities
        .iter()
        .any(|i| i.as_slice() == me.as_bytes())
    {
        return true;
    }
    if c.is_conversation() {
        return wake.everyone || here;
    }
    let may = may_mention_everyone(c, sender, channel, now);
    if (wake.everyone || here) && may {
        return true;
    }
    let Some(mine) = c.members.get(me) else {
        return false;
    };
    wake.roles.iter().any(|r| {
        mine.roles.contains(r) && c.roles.get(r).is_some_and(|role| may || role.mentionable)
    })
}

pub(crate) fn may_mention_everyone(
    c: &Community,
    sender: &PublicKey,
    channel: Id,
    now: u64,
) -> bool {
    c.channel_permissions(sender, channel, now)
        .contains(Permissions::MENTION_EVERYONE)
}

/// 64 hex digits as 32 bytes: an identity key as mentions write it.
pub fn hex32(text: &str) -> Option<Vec<u8>> {
    if text.len() != 64 {
        return None;
    }
    (0..32)
        .map(|i| u8::from_str_radix(text.get(2 * i..2 * i + 2)?, 16).ok())
        .collect()
}

/// Whether `word` stands in `text` with no letter, accent, digit or `_` just
/// after it (`@everyones` is not `@everyone`). The page marks by the same rule
/// (`TOKEN` in web/src/mentions.tsx), read from one table in both tests.
fn has_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(at, _)| {
        !text[at + word.len()..].chars().next().is_some_and(|c| {
            c.is_alphanumeric() || c == '_' || ('\u{300}'..='\u{36f}').contains(&c)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_name_members_roles_and_everyone_once_each() {
        let erin = "ab".repeat(32);
        let body = format!("hi <@{erin}> and <@&42>, <@{erin}> again, @everyone");
        let wake = wake_hints(&body).unwrap();
        assert_eq!(wake.identities, vec![vec![0xab; 32]]);
        assert_eq!(wake.roles, vec![42]);
        assert!(wake.everyone);
    }

    /// The page's test reads the same table.
    #[test]
    fn what_ends_everyone_is_what_the_page_marks() {
        let table = include_str!("../../../../web/tests/data/after-everyone.txt");
        let mut rows = 0;
        for line in table.lines().filter(|l| !l.starts_with('#')) {
            let (code, goes) = line.split_once(' ').unwrap();
            let after = char::from_u32(u32::from_str_radix(code, 16).unwrap()).unwrap();
            let named = goes.starts_with("mention");
            for word in ["@everyone", "@here"] {
                let body = format!("a {word}{after}b");
                assert_eq!(has_word(&body, word), named, "{code}");
            }
            rows += 1;
        }
        assert!(rows > 40, "{rows} rows");
    }

    #[test]
    fn here_and_lookalikes_make_no_hint() {
        for body in [
            "@here",
            "@everyones",
            "@everyone\u{301}",
            "<@&x>",
            "<@abcd>",
            "a <@ without end",
            "plain",
        ] {
            assert_eq!(wake_hints(body), None, "{body}");
        }
    }
}
