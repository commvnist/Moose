//! What a person's message carries beyond its text and files: the message
//! it replies to, custom emoji, link previews, and the reactions and edits
//! that name another message. All of it travels sealed in the message, so
//! the server learns none of it, and readers fetch nothing to show it.
//!
//! [`shown`] reads a message as it opens, keeping what is well formed and
//! dropping the rest; [`check`] refuses a malformed one before it is
//! queued, so a sender learns at once.

use moose_core::inbox::Invite;
use moose_proto::v1 as pb;

use super::library::{self, Library};
use super::polls;

/// Custom emoji one message carries at most.
pub const MAX_EMOJI: usize = 10;
/// The largest image of a custom emoji, in bytes.
pub const MAX_EMOJI_BYTES: usize = 8 * 1024;
/// Link previews one message carries at most.
pub const MAX_PREVIEWS: usize = 3;
/// The largest image of a link preview, in bytes.
pub const MAX_PREVIEW_IMAGE_BYTES: usize = 16 * 1024;
/// The longest reaction emoji, in bytes (the longest emoji sequences
/// take about 35).
pub const MAX_REACTION_BYTES: usize = 64;
const MAX_URL_BYTES: usize = 2048;
const MAX_TITLE_CHARS: usize = 300;
const MAX_DESCRIPTION_CHARS: usize = 1000;
const MAX_SITE_CHARS: usize = 100;
/// Image types an emoji or preview may carry: those every app shows
/// without running anything (no SVG).
const IMAGE_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];

/// What a person's message is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A message shown in the channel.
    Text,
    /// This sender's reaction `emoji` to message `target`, or its removal.
    Reaction {
        target: u64,
        emoji: String,
        remove: bool,
    },
    /// New text for message `target`; it counts only if the same identity
    /// sent both, which readers check.
    Edit { target: u64 },
    /// Message `target` is deleted for everyone; as an edit, it counts
    /// only from the identity that sent it.
    Deletion { target: u64 },
    /// The forum post `target` is now closed or not, and solved or not: it
    /// counts only from the post's author or a moderator, which readers
    /// check.
    PostState {
        target: u64,
        closed: bool,
        solved: bool,
    },
    /// This sender's vote on the poll `target`, in place of any before; no
    /// choices take it back. Devices count it ([`Shown::poll`]).
    Vote { target: u64, choices: Vec<u32> },
    /// Asks the other of a conversation of two into a group. It is shown
    /// nowhere as a message, and counts only there.
    Invite(Box<Invite>),
}

/// What a deletion says in the message's place to apps that know none and
/// take it for an edit.
pub const DELETED: &str = "This message was deleted.";

/// A person's message as opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub kind: Kind,
    /// The text, or an edit's new text; empty for a reaction.
    pub text: String,
    /// A post's title, as its text or an edit of it names it, bounded; empty
    /// for none, and in an edit then the first one stands.
    pub title: String,
    /// A post's tag ids, bounded. `None` in an edit leaves them as they are,
    /// and an edit with none takes them off; a text without any has `None`.
    pub tags: Option<Vec<u32>>,
    pub attachments: Vec<pb::Attachment>,
    /// The server id of the message replied to.
    pub reply_to: Option<u64>,
    /// The ref (moose-core `message_ref`) of the message a reply,
    /// reaction or edit names; readers apply it only to the message with
    /// that ref.
    pub target_ref: Option<[u8; 16]>,
    /// The custom emoji the text names; a reaction's own custom emoji.
    pub emoji: Vec<pb::CustomEmoji>,
    pub previews: Vec<pb::LinkPreview>,
    /// A text's sender profile key (32 bytes), or empty.
    pub profile_key: Vec<u8>,
    /// The call a text stands for; `None` on an ordinary text and for a
    /// value this app doesn't know, which shows as its words.
    pub call: pb::CallNote,
    /// What it says of a library: an item, a version, files added, or an
    /// edit of a version.
    pub library: Option<Library>,
    /// The poll a text is, its question being the text; bounded.
    pub poll: Option<pb::Poll>,
}

/// The message `content` shows, if it is a person's message. Malformed
/// emoji, previews and reply ids are dropped, and files beyond the most a
/// message carries, keeping the rest; a
/// malformed reaction shows nothing.
pub fn shown(content: &pb::Content) -> Option<Shown> {
    match content.kind.as_ref()? {
        pb::content::Kind::Text(t) => Some(Shown {
            kind: Kind::Text,
            text: t.body.clone(),
            title: titled(&t.title),
            tags: Some(kept_tags(&t.tags)).filter(|tags| !tags.is_empty()),
            attachments: t
                .attachments
                .iter()
                .take(crate::MAX_ATTACHMENTS)
                .cloned()
                .collect(),
            reply_to: message_id(&t.reply_to).filter(|_| t.reply_ref.len() == 16),
            target_ref: reference(&t.reply_ref).filter(|_| t.reply_to.len() == 8),
            emoji: kept_emoji(&t.emoji),
            previews: kept_previews(&t.previews, &t.body),
            // Anything but a key's length is dropped here, once.
            profile_key: if t.profile_key.len() == 32 {
                t.profile_key.clone()
            } else {
                Vec::new()
            },
            call: pb::CallNote::try_from(t.call).unwrap_or_default(),
            library: library::of_text(t),
            poll: polls::kept_poll(t.poll.as_ref()),
        }),
        pb::content::Kind::Edit(e) if e.deleted => Some(Shown {
            kind: Kind::Deletion { target: e.target },
            text: String::new(),
            title: String::new(),
            tags: None,
            attachments: Vec::new(),
            reply_to: None,
            target_ref: Some(reference(&e.target_ref)?),
            emoji: Vec::new(),
            previews: Vec::new(),
            profile_key: Vec::new(),
            call: pb::CallNote::None,
            library: None,
            poll: None,
        }),
        pb::content::Kind::Edit(e) => Some(Shown {
            kind: Kind::Edit { target: e.target },
            text: e.body.clone(),
            title: titled(&e.title),
            tags: e.tags.as_ref().map(|t| kept_tags(&t.ids)),
            attachments: Vec::new(),
            reply_to: None,
            target_ref: Some(reference(&e.target_ref)?),
            emoji: kept_emoji(&e.emoji),
            previews: kept_previews(&e.previews, &e.body),
            profile_key: Vec::new(),
            call: pb::CallNote::None,
            library: e.library.as_ref().map(library::of_edit),
            poll: None,
        }),
        pb::content::Kind::Reaction(r) => reaction_problem(r).is_none().then(|| Shown {
            kind: Kind::Reaction {
                target: r.target,
                emoji: r.emoji.clone(),
                remove: r.remove,
            },
            text: String::new(),
            title: String::new(),
            tags: None,
            attachments: Vec::new(),
            reply_to: None,
            target_ref: reference(&r.target_ref),
            emoji: r.custom.clone().into_iter().collect(),
            previews: Vec::new(),
            profile_key: Vec::new(),
            call: pb::CallNote::None,
            poll: None,
            library: None,
        }),
        pb::content::Kind::PollVote(v) => Some(Shown {
            kind: Kind::Vote {
                target: v.target,
                choices: polls::kept_choices(&v.choices),
            },
            text: String::new(),
            title: String::new(),
            tags: None,
            attachments: Vec::new(),
            reply_to: None,
            target_ref: Some(reference(&v.target_ref)?),
            emoji: Vec::new(),
            previews: Vec::new(),
            profile_key: Vec::new(),
            call: pb::CallNote::None,
            poll: None,
            library: None,
        }),
        pb::content::Kind::SpaceInvite(invite) => Some(Shown {
            kind: Kind::Invite(Box::new(Invite::read(invite)?)),
            text: String::new(),
            title: String::new(),
            tags: None,
            attachments: Vec::new(),
            reply_to: None,
            target_ref: None,
            emoji: Vec::new(),
            previews: Vec::new(),
            profile_key: Vec::new(),
            call: pb::CallNote::None,
            library: None,
            poll: None,
        }),
        pb::content::Kind::PostState(s) => Some(Shown {
            kind: Kind::PostState {
                target: s.target,
                closed: s.closed,
                solved: s.solved,
            },
            text: String::new(),
            title: String::new(),
            tags: None,
            attachments: Vec::new(),
            reply_to: None,
            target_ref: Some(reference(&s.target_ref)?),
            emoji: Vec::new(),
            previews: Vec::new(),
            profile_key: Vec::new(),
            call: pb::CallNote::None,
            library: None,
            poll: None,
        }),
        _ => None,
    }
}

/// A title that another app sent, as it may be shown: trimmed, and no longer
/// than one may be.
pub(crate) fn titled(title: &str) -> String {
    title.trim().chars().take(crate::MAX_TITLE).collect()
}

/// The tags of a post that another app sent, as they may be shown: no id
/// twice or 0, and at most [`crate::MAX_POST_TAGS`].
fn kept_tags(ids: &[u32]) -> Vec<u32> {
    let mut kept = Vec::new();
    for &id in ids {
        if kept.len() < crate::MAX_POST_TAGS && id != 0 && !kept.contains(&id) {
            kept.push(id);
        }
    }
    kept
}

fn check_tags(ids: &[u32]) -> Result<(), &'static str> {
    if kept_tags(ids).len() != ids.len() {
        return Err("A post has up to 5 tags, each once.");
    }
    Ok(())
}

/// Whether `content`, sent in the thread message `thread` roots (`library`:
/// of a library channel), changes what the root shows in a list: it is then
/// sent marked as a headline. Never outside a thread.
pub fn is_headline(content: &pb::Content, thread: Option<u64>, library: bool) -> bool {
    let Some(root) = thread else {
        return false;
    };
    match &content.kind {
        // A deletion is never one: the server tells of it in its own way.
        Some(pb::content::Kind::Edit(e)) => !e.deleted && (library || e.target == root),
        Some(pb::content::Kind::PostState(s)) => s.target == root,
        Some(pb::content::Kind::Text(t)) => {
            t.library_version.is_some() || t.library_addition.is_some()
        }
        _ => false,
    }
}

/// Why `content` can't be sent as a person's message, in words for them.
pub fn check(content: &pb::Content) -> Result<(), &'static str> {
    match &content.kind {
        Some(pb::content::Kind::Text(t)) => {
            let none = t.reply_to.is_empty() && t.reply_ref.is_empty();
            if !(none || (t.reply_to.len() == 8 && t.reply_ref.len() == 16)) {
                return Err("That reply names no message.");
            }
            polls::check_poll(t)?;
            check_tags(&t.tags)?;
            library::check(t)?;
            check_emoji(&t.emoji)?;
            check_previews(&t.previews, &t.body)
        }
        Some(pb::content::Kind::Edit(e)) => {
            // A post of files alone has no text, and may still be retitled.
            // So may a version with no notes, of which it says something.
            if e.body.trim().is_empty() && e.title.is_empty() && e.library.is_none() {
                return Err("An edited message needs some text.");
            }
            if e.title.chars().count() > crate::MAX_TITLE {
                return Err("Give the post a title of up to 100 characters.");
            }
            if e.target_ref.len() != 16 {
                return Err("That edit names no message.");
            }
            check_tags(e.tags.as_ref().map_or(&[], |t| &t.ids))?;
            library::check_reason(e.library.as_ref().map_or("", |l| &l.reason))?;
            check_emoji(&e.emoji)?;
            check_previews(&e.previews, &e.body)
        }
        Some(pb::content::Kind::Reaction(r)) => reaction_problem(r).map_or(Ok(()), Err),
        Some(pb::content::Kind::PostState(s)) if s.target_ref.len() != 16 => {
            Err("That names no post.")
        }
        Some(pb::content::Kind::PostState(_)) => Ok(()),
        Some(pb::content::Kind::PollVote(v)) => polls::vote_problem(v).map_or(Ok(()), Err),
        Some(pb::content::Kind::SpaceInvite(invite)) => match Invite::read(invite) {
            Some(_) => Ok(()),
            None => Err("That invites nobody anywhere."),
        },
        _ => Err("That isn't a message."),
    }
}

/// A server message id as a reply or deletion names it: 8 bytes,
/// big-endian.
fn message_id(bytes: &[u8]) -> Option<u64> {
    <[u8; 8]>::try_from(bytes).ok().map(u64::from_be_bytes)
}

fn reference(bytes: &[u8]) -> Option<[u8; 16]> {
    bytes.try_into().ok()
}

fn reaction_problem(r: &pb::Reaction) -> Option<&'static str> {
    if r.target_ref.len() != 16 {
        return Some("That reaction names no message.");
    }
    if r.emoji.is_empty()
        || r.emoji.len() > MAX_REACTION_BYTES
        || r.emoji.chars().any(char::is_control)
    {
        return Some("That reaction isn't an emoji.");
    }
    match &r.custom {
        Some(c) if !emoji_ok(c) || r.emoji != format!(":{}:", c.name) => {
            Some("That custom emoji can't be sent.")
        }
        _ => None,
    }
}

fn emoji_ok(e: &pb::CustomEmoji) -> bool {
    (2..=32).contains(&e.name.len())
        && e.name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && IMAGE_TYPES.contains(&e.r#type.as_str())
        && !e.image.is_empty()
        && e.image.len() <= MAX_EMOJI_BYTES
}

/// The well-formed emoji of `list`, the first of each name, at most
/// [`MAX_EMOJI`].
fn kept_emoji(list: &[pb::CustomEmoji]) -> Vec<pb::CustomEmoji> {
    let mut kept: Vec<pb::CustomEmoji> = Vec::new();
    for e in list.iter().filter(|e| emoji_ok(e)) {
        if kept.len() == MAX_EMOJI {
            break;
        }
        if !kept.iter().any(|k| k.name == e.name) {
            kept.push(e.clone());
        }
    }
    kept
}

fn check_emoji(list: &[pb::CustomEmoji]) -> Result<(), &'static str> {
    if list.len() > MAX_EMOJI {
        return Err("Use up to 10 custom emoji in one message.");
    }
    if kept_emoji(list).len() != list.len() {
        return Err("A custom emoji in that message can't be sent.");
    }
    Ok(())
}

/// Whether `p` previews a link that `body` holds, within the limits.
fn preview_ok(p: &pb::LinkPreview, body: &str) -> bool {
    (p.url.starts_with("https://") || p.url.starts_with("http://"))
        && p.url.len() <= MAX_URL_BYTES
        && body.contains(p.url.as_str())
        && p.title.chars().count() <= MAX_TITLE_CHARS
        && p.description.chars().count() <= MAX_DESCRIPTION_CHARS
        && p.site.chars().count() <= MAX_SITE_CHARS
        && (p.image.is_empty()
            || (IMAGE_TYPES.contains(&p.image_type.as_str())
                && p.image.len() <= MAX_PREVIEW_IMAGE_BYTES))
}

fn kept_previews(list: &[pb::LinkPreview], body: &str) -> Vec<pb::LinkPreview> {
    list.iter()
        .filter(|p| preview_ok(p, body))
        .take(MAX_PREVIEWS)
        .cloned()
        .collect()
}

fn check_previews(list: &[pb::LinkPreview], body: &str) -> Result<(), &'static str> {
    if list.len() > MAX_PREVIEWS || list.iter().any(|p| !preview_ok(p, body)) {
        return Err("A link preview in that message can't be sent.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn emoji(name: &str, bytes: usize) -> pb::CustomEmoji {
        pb::CustomEmoji {
            name: name.into(),
            r#type: "image/webp".into(),
            image: vec![1; bytes],
        }
    }

    fn text(body: &str) -> pb::Text {
        pb::Text {
            body: body.into(),
            ..Default::default()
        }
    }

    fn content(kind: pb::content::Kind) -> pb::Content {
        pb::Content { kind: Some(kind) }
    }

    #[test]
    fn a_reply_names_a_message_by_its_eight_byte_id() {
        let mut t = text("yes");
        t.reply_to = 7u64.to_be_bytes().to_vec();
        t.reply_ref = vec![1; 16];
        let shown = shown(&content(pb::content::Kind::Text(t.clone()))).unwrap();
        assert_eq!(shown.reply_to, Some(7));
        assert_eq!(shown.target_ref, Some([1; 16]));
        assert!(check(&content(pb::content::Kind::Text(t.clone()))).is_ok());
        // A reply that doesn't say which message it means names none.
        let mut unbound = t.clone();
        unbound.reply_ref.clear();
        assert_eq!(shown_reply(&unbound), None);
        assert!(check(&content(pb::content::Kind::Text(unbound))).is_err());
        t.reply_to = vec![7];
        assert_eq!(shown_reply(&t), None);
        assert!(check(&content(pb::content::Kind::Text(t))).is_err());
    }

    fn shown_reply(t: &pb::Text) -> Option<u64> {
        shown(&content(pb::content::Kind::Text(t.clone())))
            .unwrap()
            .reply_to
    }

    #[test]
    fn emoji_over_the_limits_are_dropped_on_opening_and_refused_on_sending() {
        let mut t = text(":ok: :big:");
        t.emoji = vec![
            emoji("ok", MAX_EMOJI_BYTES),
            emoji("big", MAX_EMOJI_BYTES + 1),
            emoji("x", 10),
            emoji("ok", 5),
        ];
        let kept = shown(&content(pb::content::Kind::Text(t.clone())))
            .unwrap()
            .emoji;
        assert_eq!(kept, vec![emoji("ok", MAX_EMOJI_BYTES)]);
        assert!(check(&content(pb::content::Kind::Text(t))).is_err());
        let mut many = text("");
        many.emoji = (0..=MAX_EMOJI)
            .map(|i| emoji(&format!("e{i}"), 4))
            .collect();
        assert_eq!(
            shown(&content(pb::content::Kind::Text(many.clone())))
                .unwrap()
                .emoji
                .len(),
            MAX_EMOJI
        );
        assert!(check(&content(pb::content::Kind::Text(many))).is_err());
    }

    #[test]
    fn a_message_shows_no_more_files_than_one_can_be_sent_with() {
        let mut t = text("look");
        t.attachments = vec![pb::Attachment::default(); 30_000];
        let shown = shown(&content(pb::content::Kind::Text(t))).unwrap();
        assert_eq!(shown.attachments.len(), crate::MAX_ATTACHMENTS);
    }

    #[test]
    fn a_preview_counts_only_for_a_web_link_the_text_holds() {
        let preview = |url: &str| pb::LinkPreview {
            url: url.into(),
            title: "Title".into(),
            ..Default::default()
        };
        let mut t = text("see https://example.com/a and javascript:alert(1)");
        t.previews = vec![
            preview("https://example.com/a"),
            preview("https://example.com/b"),
            preview("javascript:alert(1)"),
        ];
        let kept = shown(&content(pb::content::Kind::Text(t.clone())))
            .unwrap()
            .previews;
        assert_eq!(kept, vec![preview("https://example.com/a")]);
        assert!(check(&content(pb::content::Kind::Text(t))).is_err());
        let mut svg = text("https://example.com/a");
        svg.previews = vec![pb::LinkPreview {
            image_type: "image/svg+xml".into(),
            image: vec![1],
            ..preview("https://example.com/a")
        }];
        assert!(
            shown(&content(pb::content::Kind::Text(svg)))
                .unwrap()
                .previews
                .is_empty()
        );
    }

    #[test]
    fn a_call_note_this_app_does_not_know_shows_as_its_words() {
        let note = |call: i32| {
            let mut t = text("Missed call");
            t.call = call;
            let shown = shown(&content(pb::content::Kind::Text(t))).unwrap();
            (shown.text, shown.call)
        };
        let words = || "Missed call".to_owned();
        assert_eq!(note(1), (words(), pb::CallNote::Missed));
        assert_eq!(note(9), (words(), pb::CallNote::None));
    }

    #[test]
    fn a_reaction_is_one_emoji_and_a_custom_one_names_its_image() {
        let reaction = |e: &str, custom: Option<pb::CustomEmoji>| {
            content(pb::content::Kind::Reaction(pb::Reaction {
                target: 3,
                emoji: e.into(),
                custom,
                remove: false,
                target_ref: vec![2; 16],
            }))
        };
        let thumbs = shown(&reaction("👍", None)).unwrap();
        assert_eq!(
            thumbs.kind,
            Kind::Reaction {
                target: 3,
                emoji: "👍".into(),
                remove: false
            }
        );
        assert!(check(&reaction(":party:", Some(emoji("party", 4)))).is_ok());
        for bad in [
            reaction("", None),
            reaction(&"a".repeat(MAX_REACTION_BYTES + 1), None),
            reaction("a\u{202e}b\n", None),
            reaction(":other:", Some(emoji("party", 4))),
            content(pb::content::Kind::Reaction(pb::Reaction {
                target: 3,
                emoji: "👍".into(),
                ..Default::default()
            })),
        ] {
            assert!(shown(&bad).is_none());
            assert!(check(&bad).is_err());
        }
    }

    #[test]
    fn what_changes_a_roots_listing_is_a_headline() {
        let edit = |target| {
            content(pb::content::Kind::Edit(pb::Edit {
                target,
                ..Default::default()
            }))
        };
        let state = |target| {
            content(pb::content::Kind::PostState(pb::PostState {
                target,
                ..Default::default()
            }))
        };
        let version = content(pb::content::Kind::Text(pb::Text {
            library_version: Some(Default::default()),
            ..Default::default()
        }));
        let addition = content(pb::content::Kind::Text(pb::Text {
            library_addition: Some(Default::default()),
            ..Default::default()
        }));
        let reply = content(pb::content::Kind::Text(text("reply")));
        for (what, content, library, is) in [
            ("the root's edit", edit(7), false, true),
            ("a reply's edit", edit(8), false, false),
            ("any edit in a library", edit(8), true, true),
            ("the root's state", state(7), false, true),
            ("another's state", state(8), true, false),
            ("a version", version.clone(), false, true),
            ("an addition", addition, false, true),
            ("a reply", reply, true, false),
        ] {
            assert_eq!(is_headline(&content, Some(7), library), is, "{what}");
        }
        assert!(!is_headline(&edit(7), None, true));
        assert!(!is_headline(&version, None, false));
    }

    #[test]
    fn a_state_names_its_post_and_says_both_things() {
        let mut s = pb::PostState {
            target: 7,
            target_ref: vec![4; 16],
            closed: true,
            solved: false,
        };
        let state = |s: &pb::PostState| content(pb::content::Kind::PostState(s.clone()));
        let read = shown(&state(&s)).unwrap();
        assert_eq!(
            read.kind,
            Kind::PostState {
                target: 7,
                closed: true,
                solved: false
            }
        );
        assert_eq!(read.target_ref, Some([4; 16]));
        assert!(check(&state(&s)).is_ok());
        s.target_ref.clear();
        assert!(shown(&state(&s)).is_none());
        assert!(check(&state(&s)).is_err());
    }

    #[test]
    fn a_post_shows_five_tags_at_most() {
        let mut t = pb::Text {
            body: "body".into(),
            tags: vec![3, 0, 3, 1, 2, 4, 5, 6],
            ..Default::default()
        };
        let text = |t: &pb::Text| content(pb::content::Kind::Text(t.clone()));
        assert_eq!(shown(&text(&t)).unwrap().tags, Some(vec![3, 1, 2, 4, 5]));
        assert!(check(&text(&t)).is_err());
        t.tags = vec![1, 2, 3, 4, 5];
        assert!(check(&text(&t)).is_ok());
        t.tags = vec![1, 1];
        assert!(check(&text(&t)).is_err());
        // An edit that names no tags isn't one that takes them off.
        let mut e = pb::Edit {
            body: "body".into(),
            target_ref: vec![4; 16],
            ..Default::default()
        };
        let edit = |e: &pb::Edit| content(pb::content::Kind::Edit(e.clone()));
        assert_eq!(shown(&edit(&e)).unwrap().tags, None);
        e.tags = Some(pb::PostTags { ids: Vec::new() });
        assert_eq!(shown(&edit(&e)).unwrap().tags, Some(Vec::new()));
        e.tags = Some(pb::PostTags { ids: vec![9; 6] });
        assert_eq!(shown(&edit(&e)).unwrap().tags, Some(vec![9]));
        assert!(check(&edit(&e)).is_err());
    }

    #[test]
    fn an_edit_needs_text_and_control_messages_are_not_shown() {
        let edit = |body: &str| {
            content(pb::content::Kind::Edit(pb::Edit {
                target: 9,
                body: body.into(),
                target_ref: vec![3; 16],
                ..Default::default()
            }))
        };
        assert_eq!(
            shown(&edit("fixed")).unwrap().kind,
            Kind::Edit { target: 9 }
        );
        assert!(check(&edit("fixed")).is_ok());
        assert!(check(&edit("  ")).is_err());
        let retitled = |title: &str| {
            content(pb::content::Kind::Edit(pb::Edit {
                target: 9,
                title: title.into(),
                target_ref: vec![3; 16],
                ..Default::default()
            }))
        };
        assert!(check(&retitled("Dark mode")).is_ok());
        assert!(check(&retitled(&"a".repeat(crate::MAX_TITLE + 1))).is_err());
        let long = format!("  {}  ", "é".repeat(crate::MAX_TITLE + 1));
        assert_eq!(
            shown(&retitled(&long)).unwrap().title,
            "é".repeat(crate::MAX_TITLE)
        );
        let control = content(pb::content::Kind::EntriesRequest(
            pb::EntriesRequest::default(),
        ));
        assert!(shown(&control).is_none());
        assert!(check(&control).is_err());
    }
}
