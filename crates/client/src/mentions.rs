//! Mentions in a text's body, as the app writes them: `<@{identity key in
//! hex}>` names a member, `<@&{role id}>` a role, and `@everyone` and
//! `@here` (whole words) their groups. The body is encrypted with the rest
//! of the message; the server learns only the wake hints made here, so it
//! can wake the devices of those named (design 0003). `@here` names who is
//! online, whose devices need no waking, so it makes no hint.

use comvoip_proto::v1 as pb;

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

/// 64 hex digits as 32 bytes.
fn hex32(text: &str) -> Option<Vec<u8>> {
    if text.len() != 64 {
        return None;
    }
    (0..32)
        .map(|i| u8::from_str_radix(text.get(2 * i..2 * i + 2)?, 16).ok())
        .collect()
}

/// Whether `word` stands in `text` with no letter, digit or `_` just
/// after it (`@everyones` is not `@everyone`).
fn has_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(at, _)| {
        !text[at + word.len()..]
            .chars()
            .next()
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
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

    #[test]
    fn here_and_lookalikes_make_no_hint() {
        for body in [
            "@here",
            "@everyones",
            "<@&x>",
            "<@abcd>",
            "a <@ without end",
            "plain",
        ] {
            assert_eq!(wake_hints(body), None, "{body}");
        }
    }
}
