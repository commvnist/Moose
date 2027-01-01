//! Polls: a text whose words are the question, and the votes on it. Both
//! come from other people's apps, so their number and length are bounded as
//! they are read. The server sees neither; devices count the votes.

use std::borrow::Cow;

use moose_proto::v1 as pb;

pub const MIN_OPTIONS: usize = 2;
pub const MAX_OPTIONS: usize = 10;
/// The longest an option is, in characters.
pub const MAX_OPTION_CHARS: usize = 100;

fn poll_ok(poll: &pb::Poll) -> bool {
    (MIN_OPTIONS..=MAX_OPTIONS).contains(&poll.options.len())
        && poll
            .options
            .iter()
            .all(|o| !o.trim().is_empty() && o.chars().count() <= MAX_OPTION_CHARS)
}

/// The poll of a text as it may be shown: one out of bounds is dropped, and
/// the text stands as words alone.
pub(crate) fn kept_poll(poll: Option<&pb::Poll>) -> Option<pb::Poll> {
    poll.filter(|p| poll_ok(p)).cloned()
}

/// Why the poll of the text `t` can't be sent.
pub(crate) fn check_poll(t: &pb::Text) -> Result<(), &'static str> {
    match &t.poll {
        None => Ok(()),
        Some(_) if t.body.trim().is_empty() => Err("Give the poll a question."),
        Some(p) if !poll_ok(p) => Err("A poll has 2 to 10 options of up to 100 characters."),
        Some(_) => Ok(()),
    }
}

/// Why the vote `v` can't be sent.
pub(crate) fn vote_problem(v: &pb::PollVote) -> Option<&'static str> {
    if v.target_ref.len() != 16 {
        return Some("That vote names no poll.");
    }
    let chosen = |c: &u32| (*c as usize) < MAX_OPTIONS;
    (v.choices.len() > MAX_OPTIONS || !v.choices.iter().all(chosen))
        .then_some("That vote names no option of the poll.")
}

/// The choices of a vote as they are kept: no more than it takes to see that
/// there are too many, so that such a vote still counts for nothing.
pub(crate) fn kept_choices(choices: &[u32]) -> Vec<u32> {
    choices.iter().take(MAX_OPTIONS + 1).copied().collect()
}

/// What word rules look at: the words, and a poll's options.
pub(crate) fn judged<'a>(text: &'a str, poll: Option<&pb::Poll>) -> Cow<'a, str> {
    match poll {
        None => Cow::Borrowed(text),
        Some(p) => Cow::Owned(format!("{text}\n{}", p.options.join("\n"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::rich;

    fn text(options: &[&str]) -> pb::Content {
        let poll = pb::Poll {
            options: options.iter().map(|&o| o.into()).collect(),
            ..Default::default()
        };
        let text = pb::Text {
            body: "Where to?".into(),
            poll: Some(poll),
            ..Default::default()
        };
        pb::Content {
            kind: Some(pb::content::Kind::Text(text)),
        }
    }

    #[test]
    fn a_poll_out_of_bounds_is_refused_and_one_from_elsewhere_dropped() {
        let long = "x".repeat(MAX_OPTION_CHARS + 1);
        let eleven = ["a"; MAX_OPTIONS + 1];
        let bad: [&[&str]; 4] = [&["a"], &eleven, &["a", " "], &["a", &long]];
        for options in bad {
            assert!(rich::check(&text(options)).is_err(), "{options:?}");
            let shown = rich::shown(&text(options)).unwrap();
            assert_eq!((shown.poll, shown.text.as_str()), (None, "Where to?"));
        }
        let longest = "é".repeat(MAX_OPTION_CHARS);
        let good = text(&["a", &longest]);
        assert!(rich::check(&good).is_ok());
        assert_eq!(rich::shown(&good).unwrap().poll.unwrap().options.len(), 2);
    }

    #[test]
    fn a_vote_names_a_poll_and_its_options_and_one_too_long_is_cut() {
        let vote = |choices: Vec<u32>, named: usize| pb::Content {
            kind: Some(pb::content::Kind::PollVote(pb::PollVote {
                target: 5,
                target_ref: vec![1; named],
                choices,
            })),
        };
        assert!(rich::check(&vote(vec![0, 9], 16)).is_ok());
        assert!(rich::check(&vote(Vec::new(), 16)).is_ok());
        assert!(rich::check(&vote(vec![10], 16)).is_err());
        assert!(rich::check(&vote(vec![0], 15)).is_err());
        assert!(rich::shown(&vote(vec![0], 15)).is_none());
        let shown = rich::shown(&vote(vec![3; 1000], 16)).unwrap();
        let rich::Kind::Vote { target, choices } = shown.kind else {
            panic!("no vote");
        };
        assert_eq!((target, choices.len()), (5, MAX_OPTIONS + 1));
    }

    #[test]
    fn word_rules_read_the_options_too() {
        let poll = pb::Poll {
            options: vec!["tea".into(), "coffee".into()],
            ..Default::default()
        };
        assert_eq!(judged("Which?", Some(&poll)), "Which?\ntea\ncoffee");
        assert_eq!(judged("Which?", None), "Which?");
    }
}
