//! Which tags there are of a text, and which a device wants, over what the log
//! says: both sides work them out alike, or nobody would be woken.
//!
//! A tag is for one channel or for the whole space (channel 0). Of a channel
//! that everyone may view a text has both. So a device that hears every such
//! channel alike leaves a few tags for all of them, also for ones made later,
//! and one that muted some leaves one for each of the others. A channel that
//! not everyone may view has its own tags alone, which who isn't in it isn't
//! woken by.

use std::collections::{BTreeMap, BTreeSet};

use moose_core::community::{Community, Id};
use moose_core::keys::PublicKey;
use moose_core::names::{KeyId, NamesKey, NamesKeys};
use moose_core::wake::{self, About, Left, Needs, Tag, WakeKey};

use crate::messages::mentions::{self, Named};

/// How many tags of one period a device leaves: the smallest that holds those
/// it wants, filled up, so that the number says little.
const SIZES: [usize; 5] = [64, 128, 256, 512, 1024];
/// One in so many of those that fill up looks like one for a mention.
const FILLER_MENTIONS: u64 = 8;

/// What hears of something.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Who {
    Person([u8; 32]),
    Role(Id),
    Everyone,
    /// Who hears of every text.
    All,
    Thread(u64),
    /// A device, in a conversation.
    Device([u8; 32]),
}

impl Who {
    /// Whether it is for those who hear of texts that name nobody.
    pub(crate) fn is_of_texts(&self) -> bool {
        matches!(self, Who::All | Who::Thread(_))
    }

    fn about(&self) -> About<'_> {
        match self {
            Who::Person(id) => About::Person(id),
            Who::Role(id) => About::Role(*id),
            Who::Everyone => About::Everyone,
            Who::All => About::Text,
            Who::Thread(id) => About::Thread(*id),
            Who::Device(id) => About::Device(id),
        }
    }
}

/// Whom a text wakes: what it is to show for that, and the tags it names, each
/// in a channel or in all of the space (0).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Naming {
    pub(crate) shows: Needs,
    pub(crate) who: BTreeSet<(Id, Who)>,
}

/// The channels a tag for `channel` is made in.
fn scopes(c: &Community, channel: Id) -> Vec<Id> {
    match c.everyone_may_view(channel) {
        true => vec![0, channel],
        false => vec![channel],
    }
}

/// Whom a text of `me` in `channel`, in `thread` (0: in none), wakes, that
/// names `named`.
pub(crate) fn naming(
    c: &Community,
    me: &PublicKey,
    (channel, thread): (Id, u64),
    named: Option<&Named>,
    now: u64,
) -> Naming {
    if c.is_conversation() {
        // Each device has a tag of its own, which the two sides of a direct
        // conversation so don't share.
        let others = || c.members.iter().filter(|(id, _)| *id != me);
        let devices = others().flat_map(|(_, m)| m.account.devices().keys());
        let devices = devices.map(|device| Who::Device(*device.as_bytes()));
        let named = others().map(|(id, _)| *id.as_bytes()).filter(|id| {
            named.is_some_and(|named| named.everyone || named.identities.contains(id))
        });
        let who = devices.chain(named.map(Who::Person));
        return Naming {
            shows: Needs::Talk,
            who: who.map(|who| (0, who)).collect(),
        };
    }
    let mut who = BTreeSet::from([Who::All]);
    let mut shows = Needs::Text;
    if let Some(named) = named {
        let all = mentions::may_mention_everyone(c, me, channel, now);
        if named.everyone && all {
            shows = Needs::Everyone;
            who.insert(Who::Everyone);
        } else {
            for role in &named.roles {
                let Some(open) = c.roles.get(role).map(|role| role.mentionable) else {
                    continue;
                };
                if open || all {
                    shows = shows.max(if open {
                        Needs::Mention
                    } else {
                        Needs::Everyone
                    });
                    who.insert(Who::Role(*role));
                }
            }
            for id in named.identities.iter().filter(|id| *id != me.as_bytes()) {
                shows = shows.max(Needs::Mention);
                who.insert(Who::Person(*id));
            }
        }
    }
    let scopes = scopes(c, channel);
    let mut all: BTreeSet<(Id, Who)> = who
        .iter()
        .flat_map(|who| scopes.iter().map(|scope| (*scope, *who)))
        .collect();
    if thread != 0 {
        all.insert((channel, Who::Thread(thread)));
    }
    Naming { shows, who: all }
}

/// What a device is told of: everything, mentions, or nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    #[default]
    Nothing,
    Mentions,
    All,
}

/// What a person chose for a space on this device.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Choice {
    pub level: Level,
    /// Quiet until then (Unix ms): it is woken, and shows that without a sound.
    pub until: Option<u64>,
    /// What was chosen for single channels: a level, if another, and a quiet
    /// time.
    pub channels: BTreeMap<Id, (Option<Level>, Option<u64>)>,
    /// Threads by channel and root, and whether they are followed.
    pub threads: BTreeMap<(Id, u64), bool>,
}

/// A tag a device wants to be woken by, and what it then shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Wanted {
    pub left: Left,
    /// As [`Choice::until`].
    pub until: Option<u64>,
}

/// What to leave of one place: who hears, what they need and whether it is
/// urgent.
type Kept = BTreeMap<(Id, Who), (Needs, bool, Option<u64>)>;

/// What `device` of `me`, who reads `channels`, wants to hear of, as `chosen`.
pub(crate) fn wanted(
    c: &Community,
    me: &PublicKey,
    device: &PublicKey,
    channels: &[Id],
    chosen: &Choice,
) -> Kept {
    let mut kept = Kept::new();
    if c.is_conversation() {
        let own = match chosen.level {
            Level::All => Who::Device(*device.as_bytes()),
            Level::Mentions => Who::Person(*me.as_bytes()),
            Level::Nothing => return kept,
        };
        kept.insert((0, own), (Needs::Talk, true, chosen.until));
        return kept;
    }
    let of = |channel: Id| {
        let (level, until) = chosen.channels.get(&channel).copied().unwrap_or_default();
        (level.unwrap_or(chosen.level), until.max(chosen.until))
    };
    let (open, hidden): (Vec<Id>, Vec<Id>) = channels
        .iter()
        .partition(|channel| c.everyone_may_view(**channel));
    // Where all that everyone may view are heard alike, those to come are too.
    let whole = (chosen.level, chosen.until);
    let alike = open.iter().all(|channel| of(*channel) == whole);
    let scopes: Vec<(Id, (Level, Option<u64>))> = match alike {
        true => (hidden.iter().map(|channel| (*channel, of(*channel))))
            .chain([(0, whole)])
            .collect(),
        false => (channels.iter().map(|channel| (*channel, of(*channel)))).collect(),
    };
    let roles = c.members.get(me).map(|m| m.roles.clone());
    for (scope, (level, until)) in scopes {
        if level == Level::Nothing {
            continue;
        }
        kept.insert(
            (scope, Who::Person(*me.as_bytes())),
            (Needs::Mention, true, until),
        );
        kept.insert((scope, Who::Everyone), (Needs::Everyone, true, until));
        for role in roles.iter().flatten() {
            let open = c.roles.get(role).is_some_and(|role| role.mentionable);
            let needs = if open {
                Needs::Mention
            } else {
                Needs::Everyone
            };
            kept.insert((scope, Who::Role(*role)), (needs, true, until));
        }
        if level == Level::All {
            kept.insert((scope, Who::All), (Needs::Text, false, until));
        }
    }
    for ((channel, thread), follow) in &chosen.threads {
        let (level, until) = of(*channel);
        if !channels.contains(channel) || level == Level::Nothing {
            continue;
        }
        let what = match follow {
            true => (Needs::Text, true, until),
            false if level == Level::All => (Needs::Nothing, false, until),
            false => continue,
        };
        kept.insert((*channel, Who::Thread(*thread)), what);
    }
    kept
}

/// The keys that tags of `period` are made under, of those in `held` that `c`
/// names: the newest named before the period before it began, which every
/// device that was open since has, and in the order they were named each after
/// that. Who left since knows the first and none of the others.
pub(crate) fn roots(c: &Community, held: &NamesKeys, period: u32) -> Vec<NamesKey> {
    let before = wake::begins(period.saturating_sub(1));
    let mut steps: Vec<_> = c
        .names_steps
        .values()
        .map(|s| (s.order, s.at, s.id))
        .collect();
    steps.sort_unstable();
    let first = c.names_key_id.map(|id| (0, id));
    let named = steps
        .into_iter()
        .map(|(_, at, id): (usize, u64, KeyId)| (at, id));
    let held: Vec<(u64, NamesKey)> = (first.into_iter().chain(named))
        .filter_map(|(at, id)| Some((at, held.get(&id)?)))
        .collect();
    let base = held.iter().rposition(|(at, _)| *at < before);
    let from = base.unwrap_or(0);
    held.into_iter().skip(from).map(|(_, key)| key).collect()
}

/// The tags of `kept` for `period`. In a conversation they are made under the
/// newest key, so that who left can't wake those who stayed; whoever writes
/// there names those of every key.
pub(crate) fn left(c: &Community, held: &NamesKeys, kept: &Kept, period: u32) -> Vec<Wanted> {
    let mut roots = roots(c, held, period);
    let root = match c.is_conversation() {
        true => roots.pop(),
        false => roots.into_iter().next(),
    };
    let Some(key) = root.map(|root| WakeKey::new(&root, period)) else {
        return Vec::new();
    };
    let wanted = |(&(scope, who), &(needs, urgent, until)): (&(Id, Who), &_)| Wanted {
        left: Left {
            tag: key.tag(scope, who.about()),
            needs,
            urgent,
            period,
        },
        until,
    };
    kept.iter().map(wanted).collect()
}

/// The tags of `naming` in `period`.
pub(crate) fn tags(c: &Community, held: &NamesKeys, naming: &Naming, period: u32) -> Vec<Tag> {
    let mut roots = roots(c, held, period);
    if !c.is_conversation() {
        roots.truncate(1);
    }
    let keys: Vec<WakeKey> = roots
        .iter()
        .map(|root| WakeKey::new(root, period))
        .collect();
    let all = keys.iter().flat_map(|key| {
        let who = naming.who.iter();
        who.map(|(scope, who)| key.tag(*scope, who.about()))
    });
    all.collect()
}

/// What a device leaves of `wanted`, filled up in each of `periods` with tags
/// that are nobody else's, made from `own`, so that they are always the same.
/// Where it wants more than it may leave, texts nobody was named in go first.
pub(crate) fn filled(wanted: &[Left], own: &[u8; 32], periods: [u32; 2]) -> BTreeSet<Left> {
    let mut all = BTreeSet::new();
    for period in periods {
        let mut those: Vec<Left> = wanted
            .iter()
            .filter(|w| w.period == period)
            .copied()
            .collect();
        those.sort_unstable_by_key(|w| {
            (
                !w.urgent,
                w.needs != Needs::Nothing,
                std::cmp::Reverse(w.needs),
                w.tag,
            )
        });
        those.dedup_by_key(|w| w.tag);
        let most = SIZES[SIZES.len() - 1];
        those.truncate(most);
        let size = SIZES.into_iter().find(|size| those.len() <= *size);
        let missing = size.unwrap_or(most) - those.len();
        let key = WakeKey::new(own, period);
        all.extend(those);
        all.extend((0..missing as u64).map(|number| {
            let mention = number % FILLER_MENTIONS == 0;
            Left {
                tag: key.tag(0, About::Filler(number)),
                needs: if mention { Needs::Mention } else { Needs::Text },
                urgent: mention,
                period,
            }
        }));
    }
    all
}
