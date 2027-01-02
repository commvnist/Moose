//! Automod: the filters a community's log sets (`SetCommunity.sealed_automod`),
//! applied by every member's app, since only members can read texts, or the
//! rules, which are sealed under the names key. A
//! sender's app refuses to send a text a rule matches; every receiving app
//! hides one, so a modified sender reaches no honest reader.
//!
//! Matching ignores letter case (Unicode lowercase) and nothing else:
//! accents are kept as written. Words are runs of letters, digits and `'`.
//! A keyword term matches a whole word, or a whole run of words when it
//! holds several; `*` at its start or end matches any further letters on
//! that side. Scripts written without spaces (Chinese, Japanese) are one
//! long word, so only a `*term*` matches inside them. A word, or run of
//! words, that a term of the rule's allow list matches doesn't count.
//!
//! A link starts at each `http://` or `https://` anywhere in the text, and
//! at each `www.` not preceded by a letter or digit, and runs to the next
//! space. Its host runs to the first `/`, `\`, `?`, `#` or `:` after the scheme,
//! trailing dots dropped. A links rule matches a link whose host is neither
//! an allowed domain nor a subdomain of one. Bare names such as
//! `example.com` are not links, so "file.txt" and "node.js" pass.

use std::collections::{BTreeSet, HashMap};

use moose_proto::Message as _;
use moose_proto::v1 as pb;

use crate::community::Id;
use crate::names::MAX_AUTOMOD_BYTES;

/// The most rules a community holds.
pub const MAX_RULES: usize = 10;
/// The longest term, allowed term or domain, in characters.
pub const MAX_TERM: usize = 60;
/// The longest rule name, in characters.
pub const MAX_RULE_NAME: usize = 100;

/// Why a rule set can't be set.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum RuleError {
    #[error("a community holds at most 10 automod rules")]
    TooManyRules,
    #[error("an automod rule needs a name of 1 to 100 characters")]
    Name,
    #[error("an automod rule needs a trigger")]
    NoTrigger,
    #[error("a keyword rule needs at least one term")]
    NoTerms,
    #[error(
        "each term and domain is 1 to 60 characters, holds a letter, digit or ', and has no space at either end"
    )]
    Term,
    #[error("the automod rules are too long together")]
    TooLong,
    #[error("an automod rule names a role or channel that doesn't exist")]
    Unknown,
}

/// Checks a rule set against its limits, and that what it names is there,
/// given the community's role and channel ids: for whoever sets one.
pub fn check_rules(
    rules: &pb::AutomodRules,
    roles: &BTreeSet<Id>,
    channels: &BTreeSet<Id>,
) -> Result<(), RuleError> {
    check_limits(rules)?;
    let known = |rule: &pb::AutomodRule| {
        rule.exempt_roles.iter().all(|r| roles.contains(r))
            && rule.exempt_channels.iter().all(|c| channels.contains(c))
    };
    if rules.rules.iter().all(known) {
        Ok(())
    } else {
        Err(RuleError::Unknown)
    }
}

/// Checks a rule set against its limits alone. The server can't, so an app
/// passes over one that breaks them.
pub fn check_limits(rules: &pb::AutomodRules) -> Result<(), RuleError> {
    if rules.rules.len() > MAX_RULES {
        return Err(RuleError::TooManyRules);
    }
    if rules.encoded_len() > MAX_AUTOMOD_BYTES {
        return Err(RuleError::TooLong);
    }
    for rule in &rules.rules {
        let name = rule.name.chars().count();
        if name == 0 || name > MAX_RULE_NAME || rule.name.chars().any(char::is_control) {
            return Err(RuleError::Name);
        }
        let terms: Vec<&String> = match &rule.trigger {
            None => return Err(RuleError::NoTrigger),
            Some(pb::automod_rule::Trigger::Keywords(k)) => {
                if k.terms.is_empty() {
                    return Err(RuleError::NoTerms);
                }
                k.terms.iter().chain(&k.allow).collect()
            }
            Some(pb::automod_rule::Trigger::Links(l)) => l.allowed_domains.iter().collect(),
        };
        if !terms.into_iter().all(|t| term_ok(t)) {
            return Err(RuleError::Term);
        }
    }
    Ok(())
}

/// A term or domain within its length, with no space at either end, and
/// holding something a word can be made of (a term of only `*` or
/// punctuation could never match).
fn term_ok(term: &str) -> bool {
    let n = term.chars().count();
    (1..=MAX_TERM).contains(&n)
        && term.trim() == term
        && !term.chars().any(char::is_control)
        && term.chars().any(is_word_char)
}

/// The name of the first rule that matches `text`, sent in `channel` by a
/// member holding `roles`; `None` when the text may be shown. Rules that
/// exempt the channel or one of the roles are skipped.
pub fn check<'a>(
    rules: &'a [pb::AutomodRule],
    channel: Id,
    roles: &BTreeSet<Id>,
    text: &str,
) -> Option<&'a str> {
    if text.is_empty() {
        return None;
    }
    let lower = text.to_lowercase();
    let mut words: Option<Vec<&str>> = None;
    rules
        .iter()
        .filter(|r| !r.exempt_channels.contains(&channel))
        .filter(|r| !r.exempt_roles.iter().any(|id| roles.contains(id)))
        .find(|rule| match &rule.trigger {
            Some(pb::automod_rule::Trigger::Keywords(k)) => {
                let words = words.get_or_insert_with(|| split_words(&lower));
                keywords_match(k, words)
            }
            Some(pb::automod_rule::Trigger::Links(l)) => links_match(l, &lower),
            None => false,
        })
        .map(|r| r.name.as_str())
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '\''
}

fn split_words(lower: &str) -> Vec<&str> {
    lower
        .split(|c: char| !is_word_char(c))
        .filter(|w| !w.is_empty())
        .collect()
}

/// A term parsed once: its words, and whether its first word may have
/// letters before it and its last word letters after it.
struct Pattern {
    words: Vec<String>,
    open_start: bool,
    open_end: bool,
}

impl Pattern {
    fn new(term: &str) -> Option<Self> {
        let lower = term.to_lowercase();
        let open_start = lower.starts_with('*');
        let open_end = lower.ends_with('*');
        let words: Vec<String> = split_words(&lower).into_iter().map(str::to_owned).collect();
        (!words.is_empty()).then_some(Pattern {
            words,
            open_start,
            open_end,
        })
    }

    /// Whether the pattern matches the run of words starting at `at`.
    fn matches_at(&self, words: &[&str], at: usize) -> bool {
        let n = self.words.len();
        if at + n > words.len() {
            return false;
        }
        self.words.iter().enumerate().all(|(i, p)| {
            let w = words[at + i];
            let (start, end) = (i == 0 && self.open_start, i == n - 1 && self.open_end);
            match (start, end) {
                (true, true) => w.contains(p.as_str()),
                (true, false) => w.ends_with(p.as_str()),
                (false, true) => w.starts_with(p.as_str()),
                (false, false) => w == p,
            }
        })
    }
}

fn keywords_match(k: &pb::Keywords, words: &[&str]) -> bool {
    let terms = Index::new(k.terms.iter().filter_map(|t| Pattern::new(t)).collect());
    let allow = Index::new(k.allow.iter().filter_map(|t| Pattern::new(t)).collect());
    // Words an allowed term covers don't count.
    let mut allowed = vec![false; words.len()];
    for at in 0..words.len() {
        allow.each_match(words, at, |n| allowed[at..at + n].fill(true));
    }
    (0..words.len()).any(|at| {
        let mut hit = false;
        terms.each_match(words, at, |n| {
            hit |= !allowed[at..at + n].iter().all(|&a| a)
        });
        hit
    })
}

/// Patterns filed by what their first word must be, so a long term list
/// costs a few hash lookups per word of text rather than a scan of every
/// term: an exact first word is looked up whole; one open at its end by
/// each prefix of the word, at its start by each suffix, and at both by
/// each substring.
struct Index {
    patterns: Vec<Pattern>,
    exact: HashMap<String, Vec<usize>>,
    prefix: HashMap<String, Vec<usize>>,
    suffix: HashMap<String, Vec<usize>>,
    infix: HashMap<String, Vec<usize>>,
    /// The most characters any filed first word holds: no longer piece
    /// of a word can be a key, so a long word (a run of text with no
    /// spaces) costs lookups in proportion to its length, not its square.
    longest: usize,
    /// The distinct lengths, in characters, of the keys in `infix`,
    /// shortest first: only pieces of these lengths can match one.
    infix_lengths: Vec<usize>,
}

/// Up to this many keys open at both ends, a word is searched for each
/// key in turn, which beats a lookup at every character for a few keys.
const INFIX_SEARCH_KEYS: usize = 64;

impl Index {
    fn new(patterns: Vec<Pattern>) -> Self {
        let mut index = Index {
            patterns: Vec::new(),
            exact: HashMap::new(),
            prefix: HashMap::new(),
            suffix: HashMap::new(),
            infix: HashMap::new(),
            longest: 0,
            infix_lengths: Vec::new(),
        };
        for (i, p) in patterns.iter().enumerate() {
            // The first word is open at its end only when it is also the last.
            let end = p.open_end && p.words.len() == 1;
            let map = match (p.open_start, end) {
                (false, false) => &mut index.exact,
                (false, true) => &mut index.prefix,
                (true, false) => &mut index.suffix,
                (true, true) => &mut index.infix,
            };
            map.entry(p.words[0].clone()).or_default().push(i);
            index.longest = index.longest.max(p.words[0].chars().count());
        }
        let lengths: BTreeSet<usize> = index.infix.keys().map(|k| k.chars().count()).collect();
        index.infix_lengths = lengths.into_iter().collect();
        index.patterns = patterns;
        index
    }

    /// Calls `found` with the number of words of each pattern matching
    /// the run of words starting at `at`.
    fn each_match(&self, words: &[&str], at: usize, mut found: impl FnMut(usize)) {
        if self.patterns.is_empty() {
            return;
        }
        let word = words[at];
        let mut try_all = |ids: Option<&Vec<usize>>| {
            for &i in ids.into_iter().flatten() {
                let p = &self.patterns[i];
                if p.matches_at(words, at) {
                    found(p.words.len());
                }
            }
        };
        try_all(self.exact.get(word));
        let bounds: Vec<usize> = word
            .char_indices()
            .map(|(i, _)| i)
            .chain([word.len()])
            .collect();
        let chars = bounds.len() - 1;
        let k = self.longest;
        for &b in &bounds[1..=chars.min(k)] {
            try_all(self.prefix.get(&word[..b]));
        }
        for &b in &bounds[chars.saturating_sub(k)..chars] {
            try_all(self.suffix.get(&word[b..]));
        }
        if self.infix.is_empty() {
            return;
        }
        if self.infix.len() <= INFIX_SEARCH_KEYS {
            for (key, ids) in &self.infix {
                if word.contains(key.as_str()) {
                    try_all(Some(ids));
                }
            }
            return;
        }
        for x in 0..chars {
            for &n in self.infix_lengths.iter().take_while(|&&n| x + n <= chars) {
                try_all(self.infix.get(&word[bounds[x]..bounds[x + n]]));
            }
        }
    }
}

fn links_match(l: &pb::Links, lower: &str) -> bool {
    let allowed: Vec<String> = l
        .allowed_domains
        .iter()
        .map(|d| d.trim().trim_end_matches('.').to_lowercase())
        .collect();
    links(lower).any(|host| {
        !allowed.iter().any(|d| {
            host == *d
                || host
                    .strip_suffix(d.as_str())
                    .is_some_and(|p| p.ends_with('.'))
        })
    })
}

/// The host of every link in `lower` (already lowercased).
fn links(lower: &str) -> impl Iterator<Item = &str> {
    let mut starts = Vec::new();
    for (i, _) in lower.char_indices() {
        let rest = &lower[i..];
        if let Some(after) = rest
            .strip_prefix("https://")
            .or_else(|| rest.strip_prefix("http://"))
        {
            starts.push(lower.len() - after.len());
        } else if rest.starts_with("www.") {
            let preceded = lower[..i]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric);
            if !preceded {
                starts.push(i);
            }
        }
    }
    starts.into_iter().filter_map(move |start| {
        let rest = &lower[start..];
        let end = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '/' | '\\' | '?' | '#'))
            .unwrap_or(rest.len());
        // A name and password may stand before the host, up to the last @.
        let authority = rest[..end].trim_end_matches('@');
        let from = authority.rfind('@').map_or(0, |at| at + 1);
        let host = authority[from..].split(':').next().unwrap_or_default();
        let host = host.trim_end_matches('.');
        (!host.is_empty()).then_some(host)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keywords(name: &str, terms: &[&str], allow: &[&str]) -> pb::AutomodRule {
        pb::AutomodRule {
            name: name.into(),
            trigger: Some(pb::automod_rule::Trigger::Keywords(pb::Keywords {
                terms: terms.iter().map(|t| t.to_string()).collect(),
                allow: allow.iter().map(|t| t.to_string()).collect(),
            })),
            ..Default::default()
        }
    }

    fn links_rule(allowed: &[&str]) -> pb::AutomodRule {
        pb::AutomodRule {
            name: "links".into(),
            trigger: Some(pb::automod_rule::Trigger::Links(pb::Links {
                allowed_domains: allowed.iter().map(|t| t.to_string()).collect(),
            })),
            ..Default::default()
        }
    }

    fn hits(rule: pb::AutomodRule, text: &str) -> bool {
        check(&[rule], 1, &BTreeSet::new(), text).is_some()
    }

    #[test]
    fn keyword_terms_match_whole_words_and_wildcards_open_one_side() {
        let cases = [
            (&["ass"][..], "what a class act", false),
            (&["ass"], "you ASS!", true),
            (&["ass*"], "my assets", true),
            (&["ass*"], "a class", false),
            (&["*ass"], "a class", true),
            (&["*ass*"], "classic", true),
            (&["free money"], "get FREE  money now", true),
            (&["free money"], "free moneybag", false),
            (&["free mon*"], "free moneybag", true),
            (&["café"], "un cafe", false),
            (&["*垃圾*"], "这是垃圾信息", true),
            (&["垃圾"], "这是垃圾信息", false),
        ];
        for (terms, text, expected) in cases {
            assert_eq!(
                hits(keywords("k", terms, &[]), text),
                expected,
                "{terms:?} on {text:?}"
            );
        }
    }

    #[test]
    fn allowed_terms_exempt_only_the_words_they_cover() {
        let rule = || keywords("k", &["scun*"], &["scunthorpe"]);
        assert!(!hits(rule(), "I live in Scunthorpe"));
        assert!(hits(rule(), "Scunthorpe is full of scunners"));
    }

    #[test]
    fn links_rule_catches_links_anywhere_except_allowed_domains() {
        let cases = [
            ("see (https://spam.example/x)", true),
            ("see:https://spam.example", true),
            ("visit www.spam.example today", true),
            ("visit awww.spam.example", false),
            ("read docs.rust-lang.org/book", false),
            ("https://docs.rust-lang.org/book", false),
            ("https://rust-lang.org.", false),
            ("https://evilrust-lang.org", true),
            ("https://rust-lang.org:443/x", false),
            ("file.txt and node.js", false),
            ("https://evil.example\\.rust-lang.org", true),
            ("https://rust-lang.org:x@evil.example/", true),
            ("https://me:x@rust-lang.org:443/", false),
        ];
        for (text, expected) in cases {
            assert_eq!(
                hits(links_rule(&["rust-lang.org"]), text),
                expected,
                "{text:?}"
            );
        }
    }

    #[test]
    fn exempt_channels_and_roles_skip_a_rule() {
        let mut rule = keywords("k", &["spoiler*"], &[]);
        rule.exempt_channels = vec![7];
        rule.exempt_roles = vec![3];
        let rules = [rule];
        assert_eq!(check(&rules, 1, &BTreeSet::new(), "spoilers"), Some("k"));
        assert_eq!(check(&rules, 7, &BTreeSet::new(), "spoilers"), None);
        assert_eq!(check(&rules, 1, &BTreeSet::from([3]), "spoilers"), None);
    }

    #[test]
    fn rule_sets_past_their_limits_are_refused() {
        let ids = BTreeSet::from([0]);
        let ok = pb::AutomodRules {
            rules: vec![keywords("k", &["a"], &[])],
        };
        assert_eq!(check_rules(&ok, &ids, &ids), Ok(()));
        let many = pb::AutomodRules {
            rules: vec![keywords("k", &["a"], &[]); 11],
        };
        assert_eq!(check_rules(&many, &ids, &ids), Err(RuleError::TooManyRules));
        let spaced = pb::AutomodRules {
            rules: vec![keywords("k", &[" a"], &[])],
        };
        assert_eq!(check_rules(&spaced, &ids, &ids), Err(RuleError::Term));
        let long = pb::AutomodRules {
            rules: vec![keywords("k", &[&"a".repeat(61)], &[])],
        };
        assert_eq!(check_rules(&long, &ids, &ids), Err(RuleError::Term));
        let dead = pb::AutomodRules {
            rules: vec![keywords("k", &["*!*"], &[])],
        };
        assert_eq!(check_rules(&dead, &ids, &ids), Err(RuleError::Term));
        let mut unknown = keywords("k", &["a"], &[]);
        unknown.exempt_roles = vec![9];
        let unknown = pb::AutomodRules {
            rules: vec![unknown],
        };
        assert_eq!(check_rules(&unknown, &ids, &ids), Err(RuleError::Unknown));
    }
}
