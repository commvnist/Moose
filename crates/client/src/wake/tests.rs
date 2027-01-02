//! Which tags meet, over plain values: no server and no engine.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use moose_core::community::{BenchmarkLog, Community, Id, NamesStep, Subject, benchmark_log};
use moose_core::names::{NamesKey, NamesKeys, check, key_id};
use moose_core::permissions::{Overwrite, Permissions};
use moose_core::testing::Person;
use moose_core::wake::{Left, Needs, Tag, begins};

use super::rules::*;
use super::*;
use crate::messages::mentions::wake_hints;

/// The period now; it is a day into it.
const PERIOD: u32 = 700;
const OLD_KEY: NamesKey = [1; 32];

fn now() -> u64 {
    begins(PERIOD) + 24 * 3600
}

/// A community whose owner writes, and its newcomer, who sleeps.
struct Place {
    c: Community,
    owner: &'static Person,
    sleeper: &'static Person,
    channels: Vec<Id>,
}

fn place() -> Place {
    static BUILT: LazyLock<BenchmarkLog> = LazyLock::new(|| benchmark_log(3, 10).unwrap());
    let (mut c, owner, sleeper) = (BUILT.state.clone(), &BUILT.owner, &BUILT.newcomer);
    c.names_key_id = Some(key_id([0; 8], &OLD_KEY));
    let mut channels: Vec<Id> = c.channels.keys().copied().collect();
    channels.retain(|channel| c.everyone_may_view(*channel));
    channels.truncate(4);
    c.channels.retain(|channel, _| channels.contains(channel));
    Place {
        c,
        owner,
        sleeper,
        channels,
    }
}

/// The names key named at `at`.
fn named(c: &mut Community, key: NamesKey, at: u64) {
    let id = key_id([key[0]; 8], &key);
    let step = NamesStep {
        id,
        by: c.owner,
        older: vec![],
        at,
        order: c.names_steps.len(),
    };
    c.names_steps.insert(check(&key), step);
}

impl Place {
    fn leaves(&self, chosen: &Choice, held: &[NamesKey], period: u32) -> Vec<Wanted> {
        let (me, device) = (self.sleeper.id(), self.sleeper.device.public());
        let kept = wanted(&self.c, &me, &device, &self.channels, chosen);
        let held = NamesKeys::of(&self.c, held.iter().copied());
        left(&self.c, &held, &kept, period)
    }

    /// The tags of what the owner writes, and what they show for them.
    fn writes(&self, at: (Id, u64), body: &str, held: &[NamesKey]) -> (Needs, Vec<Tag>) {
        let hints = wake_hints(body);
        let naming = naming(&self.c, &self.owner.id(), at, hints.as_ref(), now());
        let held = NamesKeys::of(&self.c, held.iter().copied());
        (naming.shows, tags(&self.c, &held, &naming, PERIOD))
    }

    /// Whether what the owner writes wakes the sleeper, who left `tags`.
    fn wakes(&self, tags: &[Wanted], at: (Id, u64), body: &str) -> bool {
        meets(tags, &self.writes(at, body, &[OLD_KEY]))
    }

    fn sleeper_is_named(&self) -> String {
        let id = self.sleeper.id();
        let hex: String = id.as_bytes().iter().map(|b| format!("{b:02x}")).collect();
        format!("<@{hex}>")
    }
}

/// As the server judges.
fn meets(left: &[Wanted], (shown, tags): &(Needs, Vec<Tag>)) -> bool {
    let met: Vec<Left> = (left.iter().map(|w| w.left))
        .filter(|left| tags.contains(&left.tag))
        .collect();
    let off = met.iter().any(|left| left.needs == Needs::Nothing);
    met.iter()
        .any(|left| left.needs.met_by(*shown) && (!off || left.urgent))
}

fn all_of(level: Level) -> Choice {
    Choice {
        level,
        ..Choice::default()
    }
}

#[test]
fn a_device_is_woken_by_what_its_level_asks_for() {
    let p = place();
    let at = (p.channels[0], 0);
    let named = p.sleeper_is_named();
    for (level, texts, mentions) in [
        (Level::All, true, true),
        (Level::Mentions, false, true),
        (Level::Nothing, false, false),
    ] {
        let tags = p.leaves(&all_of(level), &[OLD_KEY], PERIOD);
        assert_eq!(p.wakes(&tags, at, "hello"), texts, "{level:?}");
        assert_eq!(p.wakes(&tags, at, &named), mentions, "{level:?}");
        assert_eq!(p.wakes(&tags, at, "@everyone"), mentions, "{level:?}");
    }
}

/// The server holds nothing of a muted channel: it can neither wake for it nor
/// tell that it is muted. What is muted for a time only is woken, and says so.
#[test]
fn muted_is_not_registered() {
    let p = place();
    let (muted, heard) = ((p.channels[0], 0), (p.channels[1], 0));
    let mut chosen = all_of(Level::All);
    chosen
        .channels
        .insert(muted.0, (Some(Level::Nothing), None));
    let tags = p.leaves(&chosen, &[OLD_KEY], PERIOD);
    for body in ["hello", "@everyone", &p.sleeper_is_named()] {
        assert!(!p.wakes(&tags, muted, body), "{body}");
        assert!(p.wakes(&tags, heard, body), "{body}");
    }
    chosen.channels.insert(muted.0, (None, Some(5)));
    let tags = p.leaves(&chosen, &[OLD_KEY], PERIOD);
    let (_, named) = p.writes(muted, "hello", &[OLD_KEY]);
    let met = tags.iter().filter(|w| named.contains(&w.left.tag));
    assert!(met.map(|w| w.until).eq([Some(5)]));
}

/// A device that hears all alike hears a channel made while it slept, and one
/// its person may not see tells it nothing.
#[test]
fn a_few_tags_are_for_all_channels_that_everyone_may_view() {
    let mut p = place();
    let tags = p.leaves(&all_of(Level::Mentions), &[OLD_KEY], PERIOD);
    assert!(tags.len() < p.channels.len(), "{}", tags.len());
    let new = p.channels[0] + 1_000_000;
    let channel = p.c.channels[&p.channels[0]].clone();
    p.c.channels.insert(new, channel);
    let named = p.sleeper_is_named();
    assert!(p.wakes(&tags, (new, 0), &named));
    let hides = Overwrite {
        allow: Permissions(0),
        deny: Permissions::VIEW_CHANNEL,
    };
    let channel = p.c.channels.get_mut(&new).unwrap();
    channel.overwrites.insert(Subject::Role(0), hides);
    assert!(!p.wakes(&tags, (new, 0), &named));
    assert!(!p.wakes(&tags, (new, 0), "@everyone"));
}

#[test]
fn a_thread_is_heard_as_chosen_for_it() {
    let p = place();
    let channel = p.channels[0];
    let mut chosen = all_of(Level::Mentions);
    chosen.threads.insert((channel, 7), true);
    let tags = p.leaves(&chosen, &[OLD_KEY], PERIOD);
    assert!(p.wakes(&tags, (channel, 7), "hello"));
    assert!(!p.wakes(&tags, (channel, 8), "hello"));
    let mut chosen = all_of(Level::All);
    chosen.threads.insert((channel, 7), false);
    let tags = p.leaves(&chosen, &[OLD_KEY], PERIOD);
    assert!(!p.wakes(&tags, (channel, 7), "hello"));
    assert!(p.wakes(&tags, (channel, 7), &p.sleeper_is_named()));
    assert!(p.wakes(&tags, (channel, 8), "hello"));
}

/// Who may not mention everyone wakes nobody by a role that is for some alone.
#[test]
fn a_closed_role_is_named_by_who_may_name_everyone() {
    let mut p = place();
    let role = *p.c.roles.keys().find(|id| **id != 0).unwrap();
    let at = (p.channels[0], 0);
    p.c.members.get_mut(&p.sleeper.id()).unwrap().roles = BTreeSet::from([role]);
    let body = format!("<@&{role}>");
    let woken = p.leaves(&all_of(Level::Mentions), &[OLD_KEY], PERIOD);
    assert_eq!(p.writes(at, &body, &[OLD_KEY]).0, Needs::Everyone);
    assert!(p.wakes(&woken, at, &body));
    // The same of who has no such right.
    let hints = wake_hints(&body);
    let other = *(p.c.members.keys())
        .find(|id| **id != p.owner.id() && **id != p.sleeper.id())
        .unwrap();
    let of_other = naming(&p.c, &other, at, hints.as_ref(), now());
    assert_eq!(of_other.shows, Needs::Text);
    p.c.roles.get_mut(&role).unwrap().mentionable = true;
    let slept = p.leaves(&all_of(Level::Mentions), &[OLD_KEY], PERIOD);
    let of_other = naming(&p.c, &other, at, hints.as_ref(), now());
    assert_eq!(of_other.shows, Needs::Mention);
    let held = NamesKeys::of(&p.c, [OLD_KEY]);
    let named = (of_other.shows, tags(&p.c, &held, &of_other, PERIOD));
    assert!(meets(&slept, &named));
}

/// Somebody was removed and the names key changed while a phone slept: what
/// those who stayed write wakes it still, in this period and the next. A key
/// named in the period before counts from the next on.
#[test]
fn sleeping_phone_wakes_after_a_removal() {
    let mut p = place();
    let new_key = [2; 32];
    let at = (p.channels[0], 0);
    let slept: Vec<Wanted> = [PERIOD, PERIOD + 1]
        .iter()
        .flat_map(|period| p.leaves(&all_of(Level::All), &[OLD_KEY], *period))
        .collect();
    named(&mut p.c, new_key, now());
    let held = [OLD_KEY, new_key];
    let held = NamesKeys::of(&p.c, held);
    let hints = naming(&p.c, &p.owner.id(), at, None, now());
    for (period, old) in [(PERIOD, true), (PERIOD + 1, true), (PERIOD + 2, false)] {
        let named = tags(&p.c, &held, &hints, period);
        assert_eq!(meets(&slept, &(Needs::Text, named)), old, "{period}");
        let root = roots(&p.c, &held, period)[0];
        assert_eq!(root, if old { OLD_KEY } else { new_key }, "{period}");
    }
}

#[test]
fn tags_of_next_period_are_there() {
    let p = place();
    let [now, next] = [PERIOD, PERIOD + 1].map(|period| {
        let tags = p.leaves(&all_of(Level::All), &[OLD_KEY], period);
        assert!(tags.iter().all(|w| w.left.period == period));
        tags.into_iter().map(|w| w.left).collect::<Vec<_>>()
    });
    assert_eq!(now.len(), next.len());
    assert!(now.iter().all(|one| next.iter().all(|w| w.tag != one.tag)));
    let all = filled(&[now, next].concat(), &[9; 32], [PERIOD, PERIOD + 1]);
    for period in [PERIOD, PERIOD + 1] {
        assert_eq!(all.iter().filter(|w| w.period == period).count(), 64);
    }
}

/// What a device leaves is the same each time it is worked out, or it would be
/// sent anew on each connection; where there is too much, mentions stay.
#[test]
fn what_is_left_is_always_the_same_and_never_too_much() {
    let left = |n: u64, urgent| Left {
        tag: u128::from(n).to_be_bytes(),
        needs: if urgent { Needs::Mention } else { Needs::Text },
        urgent,
        period: PERIOD,
    };
    let periods = [PERIOD, PERIOD + 1];
    let some: Vec<Left> = (0..65).map(|n| left(n, n % 2 == 0)).collect();
    let all = filled(&some, &[9; 32], periods);
    assert_eq!(all.len(), 128 + 64);
    assert_eq!(all, filled(&some, &[9; 32], periods));
    assert!(some.iter().all(|one| all.contains(one)));
    let many: Vec<Left> = (0..2_000).map(|n| left(n, n >= 1_500)).collect();
    let all = filled(&many, &[9; 32], periods);
    assert_eq!(all.len(), 1024 + 64);
    assert!(many[1_500..].iter().all(|one| all.contains(one)));
    assert!(all.len() <= wake::MOST_LEFT);
}

/// In a conversation each device has a tag of its own under the newest key it
/// holds; who writes names those of each key a phone may have slept with.
#[test]
fn a_conversation_wakes_each_device_by_its_own_tag() {
    let mut p = place();
    p.c.kind = moose_proto::v1::SpaceKind::Group;
    let new_key = [2; 32];
    named(&mut p.c, new_key, now());
    let held = [OLD_KEY, new_key];
    let written = p.writes((0, 0), "hello", &held);
    assert_eq!(written.0, Needs::Talk);
    let before = p.leaves(&all_of(Level::All), &[OLD_KEY], PERIOD);
    let since = p.leaves(&all_of(Level::All), &held, PERIOD);
    assert_eq!((before.len(), since.len()), (1, 1));
    assert_ne!(before[0].left.tag, since[0].left.tag);
    assert!(meets(&before, &written) && meets(&since, &written));
    // One removed knows the old key alone, and wakes nobody who woke since.
    let removed = p.writes((0, 0), "hello", &[OLD_KEY]);
    assert!(!meets(&since, &removed));
    let mentions = p.leaves(&all_of(Level::Mentions), &held, PERIOD);
    assert!(!meets(&mentions, &written));
    let named = p.writes((0, 0), &p.sleeper_is_named(), &held);
    assert!(meets(&mentions, &named));
}

fn clock(now_ms: u64) -> Clock {
    Clock {
        now_ms,
        ..Clock::default()
    }
}

fn about(shows: Needs, people: std::ops::Range<u8>) -> Naming {
    let named = people.map(|n| (0, Who::Person([n; 32])));
    Naming {
        shows,
        who: named.chain([(0, Who::All)]).collect(),
    }
}

/// Texts that went without a name are named seconds later, several of one place
/// at once; those of who is known, at once. Before the app closes, all are.
#[test]
fn a_sealed_text_wakes_some_seconds_later() {
    let mut w = Wake::default();
    w.sent(clock(0), (1, 0), about(Needs::Text, 0..0), 10, true);
    w.sent(clock(500), (1, 0), about(Needs::Mention, 0..2), 11, true);
    w.sent(clock(500), (2, 0), about(Needs::Text, 0..0), 11, false);
    assert!(w.due(clock(500)).iter().map(|t| t.channel).eq([2]));
    assert!(w.wakeup().is_some_and(|at| (2_000..8_000).contains(&at)));
    let due = w.due(clock(8_000));
    assert_eq!(due.len(), 1);
    assert_eq!((due[0].naming.shows, due[0].at), (Needs::Mention, 11));
    assert_eq!(due[0].naming.who.len(), 3);
    w.sent(clock(9_000), (1, 0), about(Needs::Text, 0..0), 12, true);
    w.hurry();
    assert_eq!(w.due(clock(9_000)).len(), 1);
    // What the connection took with it is named on the next, and not for ever.
    w.disconnected(due);
    assert_eq!(w.due(clock(20_000)).len(), 1);
    w.sent(clock(20_000), (1, 0), about(Needs::Text, 0..0), 12, true);
    assert_eq!(w.due(clock(20_000 + TRIED_MS)).len(), 0);
}

/// Who names more than one request takes has each of them woken, and those who
/// hear of everything by the first.
#[test]
fn a_text_that_names_many_is_named_in_parts() {
    let mut w = Wake::default();
    w.sent(clock(0), (1, 0), about(Needs::Mention, 0..120), 10, true);
    w.hurry();
    let parts = w.due(clock(0));
    assert!(parts.iter().map(|p| p.naming.who.len()).eq([50, 50, 21]));
    assert!(parts[0].naming.who.contains(&(0, Who::All)));
    assert!(unnamed(parts[1].clone()).is_none());
    assert_eq!(unnamed(parts[0].clone()).unwrap().naming.who.len(), 1);
}

/// What the server has is asked for by what names all of it; where it has
/// something else, it is told the difference alone.
#[test]
fn only_what_changed_is_left() {
    let left = |n: u8| Left {
        tag: [n; 16],
        needs: Needs::Text,
        urgent: false,
        period: PERIOD,
    };
    let asked = |out: &mut Out| -> Vec<pb::SetTags> {
        let all = out.requests.take_queued_requests().into_iter();
        let sets = all.filter_map(|(_, _, request)| match request {
            Request::SetTags(set) => Some(set),
            _ => None,
        });
        sets.collect()
    };
    let mut out = Out::default();
    let mut w = Wake::default();
    w.leave_due(&mut out);
    assert!(asked(&mut out).is_empty());
    w.leave(BTreeSet::from([left(1), left(2)]));
    w.leave_due(&mut out);
    w.leave_due(&mut out);
    let first = asked(&mut out);
    assert_eq!(first.len(), 1);
    assert!(first[0].add.is_empty() && first[0].drop.is_empty());
    assert!(w.left(pb::TagsSet {
        kept: false,
        stands: vec![written(&left(2)), written(&left(3))],
    }));
    w.leave_due(&mut out);
    let second = asked(&mut out).pop().unwrap();
    assert_eq!(second.add, [written(&left(1))]);
    assert_eq!(second.drop, [vec![3; 16]]);
    let stood = BTreeSet::from([left(2), left(3)]);
    assert_eq!(second.before, wake::digest(&stood));
    assert!(w.left(pb::TagsSet {
        kept: true,
        stands: vec![],
    }));
    w.leave_due(&mut out);
    assert!(asked(&mut out).is_empty());
}
