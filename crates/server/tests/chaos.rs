//! Weeks of use under bad conditions, in minutes: people with several
//! devices write, come, go and change what they may do while connections
//! break, apps crash and servers die, as a seed draws it. Once everyone is
//! back, all must agree and nothing be lost.
//!
//! A failure names its seed and a story made as short as it still fails
//! with. To look at one again:
//!   MOOSE_CHAOS_SEED=7 MOOSE_CHAOS_MARK=... MOOSE_CHAOS_STORY="say:1:2:3:0 ..." cargo test --test chaos told_again -- --ignored --nocapture
//! Many seeds: MOOSE_CHAOS_SEEDS=1..200 cargo test --test chaos many_seeds -- --ignored --nocapture
//! With MOOSE_CHAOS_TRACE=1, all that each device asks and is told is printed.
//! The mark says which story it was: with it a repeat runs only if the seed
//! still tells the same.
//!
//! Set MOOSE_TEST_DATABASE_URL as tests/gateway.rs says.
#![cfg(target_os = "linux")]

mod common;

#[path = "chaos/breaker.rs"]
mod breaker;
#[path = "chaos/clock.rs"]
mod clock;
#[path = "chaos/device.rs"]
mod device;
#[path = "chaos/follow.rs"]
mod follow;
#[path = "chaos/host.rs"]
mod host;
#[path = "chaos/restore.rs"]
mod restore;
#[path = "chaos/story.rs"]
mod story;
#[path = "chaos/truth.rs"]
mod truth;
#[path = "chaos/world.rs"]
mod world;

use moose_core::encryption::GroupMode;
use story::{Dice, Step};
use world::World;

const ONE_SERVER: u64 = 12;
const TWO_SERVERS: u64 = 14;

/// What a story ended with.
struct Ended {
    wrong: Vec<String>,
    told: Vec<String>,
}

/// One story at a time: they share the clock.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Who a seed's story is about.
#[derive(Debug)]
struct Cast {
    mode: GroupMode,
    servers: usize,
    /// For each person, whether they have a second device.
    people: Vec<bool>,
}

fn cast(seed: u64) -> Cast {
    let mut dice = Dice(seed ^ 0xc4a0);
    let mode = if dice.below(4) == 0 {
        GroupMode::PerChannel
    } else {
        GroupMode::Shared
    };
    let people = 3 + dice.below(2);
    let servers = 1 + dice.below(2) as usize;
    let people = (0..people).map(|_| dice.below(2) == 0).collect();
    Cast {
        mode,
        servers,
        people,
    }
}

/// Tells one story from another: a seed means another one once the acts
/// or the drawing change. What an act does isn't in it.
fn mark(seed: u64, steps: &[Step]) -> String {
    let whole = format!("{:?} {}", cast(seed), text(steps));
    let hash = whole.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    });
    format!("{hash:016x}")
}

/// Refuses to repeat another story than the one asked for.
fn same_story(seed: u64, steps: &[Step]) {
    if let Ok(asked) = std::env::var("MOOSE_CHAOS_MARK") {
        assert_eq!(
            mark(seed, steps),
            asked,
            "seed {seed} tells another story by now: repeat it at the commit it failed on"
        );
    }
}

async fn told(seed: u64, steps: &[Step]) -> Ended {
    let log = common::Log::of_all_threads();
    log.clear();
    let cast = cast(seed);
    let domains = &["a.example", "b.example"][..cast.servers];
    let mut world = World::new(domains, cast.people.len(), cast.mode).await;
    world.found(2).await;
    for person in (0..cast.people.len()).filter(|&p| cast.people[p]) {
        world.add_device(person);
    }
    world.run(5_000).await;
    for step in steps {
        world.take(step).await;
    }
    world.calm().await;
    let mut wrong = world.check().await;
    if wrong.is_empty() {
        wrong.extend(world.probe().await);
    }
    if wrong.is_empty() {
        wrong.extend(world.idle().await);
    }
    // What was found as things happened, since the check.
    wrong.append(&mut world.wrong);
    let lines = log.text();
    let bad = lines
        .lines()
        .filter(|l| l.contains(" ERROR ") && !l.contains("openmls") || l.contains("panicked"));
    wrong.extend(
        bad.filter(|l| !explained(l))
            .map(|l| format!("the server logs: {l}")),
    );
    if !wrong.is_empty() {
        world.tell(world.state());
        let warned: Vec<&str> = lines
            .lines()
            .filter(|l| !l.contains(" DEBUG ") && !l.contains(" TRACE "))
            .collect();
        let from = warned.len().saturating_sub(150);
        world.tell(format!(
            "the servers logged {}:\n{}",
            warned.len(),
            warned[from..].join("\n")
        ));
    }
    let told = std::mem::take(&mut world.told);
    for host in world.hosts {
        host.end().await;
    }
    Ended { wrong, told }
}

/// Whether a line of the server's log tells of what the story did to it.
fn explained(line: &str) -> bool {
    [
        "LiveKit",
        "atabase",
        "pool timed out",
        "error communicating",
        "onnection",
        "PoolTimedOut",
        "PoolClosed",
        "clock went more",
    ]
    .iter()
    .any(|part| line.contains(part))
}

/// Leaves out what the failure doesn't need, a half, a quarter and so on
/// down to single steps.
async fn shortened(seed: u64, steps: Vec<Step>, what: &str) -> Vec<Step> {
    let mut steps = steps;
    let mut size = steps.len().div_ceil(2);
    let tries = std::env::var("MOOSE_CHAOS_TRIES")
        .ok()
        .and_then(|t| t.parse().ok())
        .unwrap_or(2);
    while size > 0 {
        let mut at = 0;
        while at < steps.len() {
            let mut fewer = steps.clone();
            fewer.drain(at..(at + size).min(steps.len()));
            let mut fails = false;
            for _ in 0..tries {
                fails = told(seed, &fewer)
                    .await
                    .wrong
                    .iter()
                    .any(|w| kind(w) == what);
                if fails {
                    break;
                }
            }
            if fails {
                steps = fewer;
                eprintln!("so far, {} steps: {}", steps.len(), text(&steps));
            } else {
                at += size;
            }
        }
        size = if size == 1 { 0 } else { size.div_ceil(2) };
    }
    steps
}

/// What a failure is about, without who and which.
fn kind(wrong: &str) -> String {
    const KINDS: [&str; 20] = [
        "twice",
        "locked out",
        "otherwise than",
        "doesn't show",
        "is lost",
        "never having had",
        "doesn't read",
        "can't write",
        "other keys",
        "asked much",
        "saves",
        "still waits",
        "never answered",
        "isn't signed in",
        "the server logs",
        "lacks changes",
        "lacks keys",
        "lacks names",
        "to be woken",
        " shows ",
    ];
    KINDS
        .iter()
        .find(|k| wrong.contains(*k))
        .unwrap_or(&"else")
        .to_string()
}

fn text(steps: &[Step]) -> String {
    steps
        .iter()
        .map(Step::to_string)
        .collect::<Vec<_>>()
        .join(" ")
}

fn steps_wanted(or: usize) -> usize {
    std::env::var("MOOSE_CHAOS_STEPS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(or)
}

fn seeds(or: &str) -> std::ops::Range<u64> {
    let seeds = std::env::var("MOOSE_CHAOS_SEEDS").unwrap_or(or.into());
    let (from, to) = seeds.split_once("..").unwrap();
    from.parse().unwrap()..to.parse().unwrap()
}

async fn seed_holds(seed: u64, count: usize) {
    let steps = story::draw(seed, count);
    same_story(seed, &steps);
    let mark = mark(seed, &steps);
    let short = std::env::var_os("MOOSE_CHAOS_SHORT").is_some();
    let mut ended = told(seed, &steps).await;
    // Some failures need the right moment too.
    for _ in 0..if short { 5 } else { 0 } {
        if ended.wrong.is_empty() {
            ended = told(seed, &steps).await;
        }
    }
    if ended.wrong.is_empty() {
        for line in ended.told.iter().filter(|l| l.contains("keys came after")) {
            eprintln!("{line}");
        }
        return;
    }
    let mut said = format!(
        "MOOSE_CHAOS_SEEDS={seed}..{} MOOSE_CHAOS_STEPS={count} MOOSE_CHAOS_MARK={mark}\n  {}\n{}\n",
        seed + 1,
        ended.wrong.join("\n  "),
        ended.told.join("\n")
    );
    if short {
        let what = kind(&ended.wrong[0]);
        let short = shortened(seed, steps, &what).await;
        said += &format!(
            "shortened: MOOSE_CHAOS_SEED={seed} MOOSE_CHAOS_MARK={} MOOSE_CHAOS_STORY=\"{}\"\n",
            self::mark(seed, &short),
            text(&short)
        );
        for _ in 0..5 {
            let ended = told(seed, &short).await;
            if ended.wrong.iter().any(|w| kind(w) == what) {
                said += &format!(
                    "  {}\n{}\n",
                    ended.wrong.join("\n  "),
                    ended.told.join("\n")
                );
                break;
            }
        }
    }
    panic!("{said}");
}

/// The seed is one whose people share one server.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_short_life_under_bad_conditions_loses_nothing() {
    let _turn = TURN.lock().await;
    clock_moves();
    seed_holds(ONE_SERVER, 12).await;
}

/// The same with people at home on two servers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_short_life_on_two_servers_loses_nothing() {
    let _turn = TURN.lock().await;
    clock_moves();
    seed_holds(TWO_SERVERS, 12).await;
}

/// Started by name, with the seeds asked for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "takes minutes: run it by name, with MOOSE_CHAOS_SEEDS=from..to"]
async fn many_seeds() {
    let _turn = TURN.lock().await;
    clock_moves();
    for seed in seeds("1..40") {
        let began = clock::real();
        seed_holds(seed, steps_wanted(120)).await;
        eprintln!(
            "seed {seed} ({}) held in {:.1} s",
            mark(seed, &story::draw(seed, steps_wanted(120))),
            (clock::real() - began).as_secs_f64()
        );
    }
}

/// A hundred conversations fail over while both sides go on: started by
/// name, for fewer or other ones with MOOSE_CHAOS_SEEDS.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "takes most of an hour: run it by name"]
async fn a_hundred_conversations_outlive_a_split() {
    let _turn = TURN.lock().await;
    clock_moves();
    let two = seeds("1..201").filter(|&s| cast(s).servers == 2);
    all_hold(two.map(|seed| {
        let mut dice = Dice(seed);
        let split = format!(
            "talk:{}:{}:1:60000 split:{}:0:{}:4000",
            dice.below(1000),
            dice.below(1000),
            dice.below(1000),
            dice.below(20)
        );
        let mut steps = story::read(&split);
        steps.extend(story::draw(seed, 5));
        (seed, steps)
    }))
    .await;
}

/// Servers put back to a backup, by `moose restore` and as a copy of the
/// disk, after people went on: started by name, for fewer or other ones with
/// MOOSE_CHAOS_SEEDS. What is promised then stands in chaos/restore.rs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "takes minutes: run it by name"]
async fn people_go_on_with_a_server_put_back_to_a_backup() {
    let _turn = TURN.lock().await;
    clock_moves();
    // Somebody uses a right there that they lost since the backup.
    let foul = seeds("1..21").map(|seed| {
        let (kind, leaves) = (seed / 2 % restore::FOUL.len() as u64, seed % 2);
        let steps = format!("talk:0:0:1:60000 foul:{kind}:{leaves}:{seed}:1000");
        (seed, story::read(&steps))
    });
    // A copy of the disk that is older than many texts in one channel: unless
    // the owner's word for it counts, nobody reads anybody afterwards.
    let unsaid = "talk:0:0:1:60000 backup:0:0:0:500 burst:0:0:0:3000 burst:1:0:0:3000 \
                  burst:2:0:0:3000 burst:3:0:0:3000 burst:1:0:0:3000 restore:0:0:0:1000";
    let drawn = seeds("1..41").map(|seed| {
        let mut dice = Dice(seed);
        let host = dice.below(2);
        let mut steps = story::read("talk:0:0:1:60000");
        steps.extend(story::draw(seed, 6));
        steps.extend(story::read(&format!("backup:0:{host}:0:1000")));
        steps.extend(story::draw(seed + 1000, 12));
        steps.extend(story::read(&format!(
            "restore:{}:{host}:{}:1000",
            dice.below(1000),
            dice.below(1000)
        )));
        steps.extend(story::draw(seed + 2000, 4));
        (seed, steps)
    });
    all_hold(
        std::iter::once((1, story::read(unsaid)))
            .chain(foul)
            .chain(drawn),
    )
    .await;
}

/// Members with a changed app, one and two, break a channel's encryption or
/// take one person out of it as fast as the server lets them: started by
/// name, for fewer or other ones with MOOSE_CHAOS_SEEDS.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "takes minutes: run it by name"]
async fn members_who_break_the_encryption_keep_nobody_out() {
    let _turn = TURN.lock().await;
    clock_moves();
    all_hold(seeds("1..41").map(|seed| {
        let mut dice = Dice(seed);
        let act = ["break", "eject"][(seed % 2) as usize];
        let mut steps = story::draw(seed, 4);
        steps.extend(story::read(&format!(
            "{act}:{}:{}:{}:0",
            dice.below(1000),
            seed / 2 % 2,
            dice.below(1000)
        )));
        steps.extend(story::draw(seed + 1000, 4));
        (seed, steps)
    }))
    .await;
}

/// Tells each story, and says which ones ended badly.
async fn all_hold(stories: impl Iterator<Item = (u64, Vec<Step>)>) {
    let (mut failed, mut all) = (Vec::new(), 0);
    for (seed, steps) in stories {
        all += 1;
        let ended = told(seed, &steps).await;
        if !ended.wrong.is_empty() {
            eprintln!(
                "MOOSE_CHAOS_SEED={seed} MOOSE_CHAOS_MARK={} MOOSE_CHAOS_STORY=\"{}\"\n  {}\n{}",
                mark(seed, &steps),
                text(&steps),
                ended.wrong.join("\n  "),
                ended.told.join("\n")
            );
            failed.push(seed);
        }
    }
    assert!(all > 0, "no story was told");
    assert!(
        failed.is_empty(),
        "{} of {all} failed: {failed:?}",
        failed.len()
    );
}

/// One story again, as a failure gave it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs MOOSE_CHAOS_STORY"]
async fn told_again() {
    let _turn = TURN.lock().await;
    let seed = std::env::var("MOOSE_CHAOS_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let steps = story::read(&std::env::var("MOOSE_CHAOS_STORY").unwrap());
    same_story(seed, &steps);
    let ended = told(seed, &steps).await;
    eprintln!(
        "MOOSE_CHAOS_MARK={}\n{}",
        mark(seed, &steps),
        ended.told.join("\n")
    );
    assert!(ended.wrong.is_empty(), "{}", ended.wrong.join("\n"));
}

/// The tests are worth nothing if the clock they set isn't the one read.
fn clock_moves() {
    let (calendar, timers) = (std::time::SystemTime::now(), std::time::Instant::now());
    clock::pass(std::time::Duration::from_secs(1000));
    assert!(calendar.elapsed().unwrap().as_secs() >= 1000);
    assert!(timers.elapsed().as_secs() >= 1000);
}
