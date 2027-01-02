//! Which releases are taken and which refused, and which waits how long.

use super::{
    made_up::{MadeUpRelease, address, image_says, newest_address},
    *,
};
use crate::{
    machine::made_up::{End, MadeUp, Page, World},
    output::Exit,
    places::Places,
    state::{Hold, Store, locks},
    time::Moment,
};
use ed25519_dalek::SigningKey;

const DAY: u64 = 86_400;

fn v(minor: u32, patch: u32) -> Version {
    Version(1, minor, patch)
}

fn ran(version: Version) -> State {
    State {
        newest_ran: Some(version),
        auto_update: Some(true),
        ..State::default()
    }
}

/// This program, as if it were of 1.0.0.
fn releases(machine: &Machine, source: Source) -> Releases<'_> {
    Releases {
        own: v(0, 0),
        ..Releases::new(machine, source)
    }
}

fn newest(world: &MadeUp, state: &State) -> Done<Release> {
    releases(&world.machine(), Source::Ours).newest(Some(state), false)
}

/// A page with this one as the newest.
fn page(release: &MadeUpRelease) -> MadeUp {
    let world = MadeUp::new();
    world.with(|w| release.publish_newest(w));
    world
}

#[test]
fn a_release_is_taken_whole_from_where_its_version_is() {
    let release = MadeUpRelease::new(v(1, 0))
        .saying("urgent yes")
        .saying("back-to 1.0.0");
    let world = page(&release);
    let machine = world.machine();
    let releases = releases(&machine, Source::Ours);
    let got = releases.newest(Some(&ran(v(0, 0))), false).unwrap();
    assert_eq!((got.version(), got.date()), (v(1, 0), Some("2027-01-02")));
    assert!(got.is_urgent() && got.back_to() == Some(v(0, 0)));
    assert_eq!(got.sha256(), Sum::of(&release.all()[SUMS]).sha256);
    // "latest" means another by now.
    world.with(|w| MadeUpRelease::new(v(2, 0)).publish_newest(w));
    let compose = &release.files["compose.yaml"];
    assert_eq!(&releases.bytes(&got, "compose.yaml").unwrap(), compose);
    assert!(releases.bytes(&got, "nothing").is_err());
}

#[test]
fn a_release_that_is_not_signed_as_it_is_is_refused() {
    type Change = fn(&mut World);
    let edit = |w: &mut World, name: &str, act: fn(&mut Vec<u8>)| {
        for address in [newest_address(name), address(v(1, 0), name)] {
            act(&mut w.pages.get_mut(&address).unwrap().body);
        }
    };
    let cases: [(&str, Change, Kind); 6] = [
        (
            "a changed sum",
            |w| {
                w.pages.get_mut(&newest_address(SUMS)).unwrap().body[0] ^= 1;
            },
            Kind::Refused,
        ),
        (
            "a file more in the sums",
            |w| {
                let sums = &mut w.pages.get_mut(&newest_address(SUMS)).unwrap().body;
                sums.extend_from_slice(format!("{}  x\n", "a".repeat(64)).as_bytes());
            },
            Kind::Refused,
        ),
        (
            "no signature",
            |w| {
                let name = newest_address(signature::FILES[0]);
                w.pages.get_mut(&name).unwrap().body.clear();
            },
            Kind::Refused,
        ),
        (
            "the signature of another release",
            |w| {
                let other = MadeUpRelease::new(v(3, 0)).all()[signature::FILES[0]].clone();
                w.pages
                    .get_mut(&newest_address(signature::FILES[0]))
                    .unwrap()
                    .body = other;
            },
            Kind::Refused,
        ),
        (
            "another key",
            |w| {
                let other = MadeUpRelease {
                    key: SigningKey::from_bytes(&[8; 32]),
                    ..MadeUpRelease::new(v(1, 0))
                };
                other.publish_newest(w);
            },
            Kind::Refused,
        ),
        (
            "a changed RELEASE",
            |w| {
                let said = &mut w.pages.get_mut(&newest_address(NOTICE)).unwrap().body;
                *said = b"Moose v9.0.0\n".to_vec();
            },
            Kind::Damaged,
        ),
    ];
    for (what, change, kind) in cases {
        let world = page(&MadeUpRelease::new(v(1, 0)));
        world.with(change);
        let fault = newest(&world, &ran(v(0, 0))).unwrap_err();
        assert!(fault.is(kind), "{what}: {fault}");
    }
    // A file changed, cut, longer, or not there after the signature was good.
    let acts: [fn(&mut Vec<u8>); 3] = [
        |data| data[0] ^= 1,
        |data| data.truncate(data.len() - 1),
        |data| data.push(0),
    ];
    for act in acts {
        let world = page(&MadeUpRelease::new(v(1, 0)));
        world.with(|w| {
            edit(w, "compose.yaml", act);
            edit(w, image::FILE, act);
        });
        let machine = world.machine();
        let releases = releases(&machine, Source::Ours);
        let got = releases.newest(Some(&ran(v(0, 0))), false).unwrap();
        assert!(
            releases
                .bytes(&got, "compose.yaml")
                .unwrap_err()
                .is(Kind::Damaged)
        );
        assert!(releases.image(&got).unwrap_err().is(Kind::Damaged));
        world.with(|w| {
            assert!(w.docker.images.is_empty());
            assert!(!w.disk.is_there(&Places::default().next()));
        });
    }
}

#[test]
fn an_older_release_is_refused_by_what_ran_here() {
    let world = page(&MadeUpRelease::new(v(1, 0)));
    assert!(newest(&world, &ran(v(1, 0))).is_ok());
    let fault = newest(&world, &ran(v(1, 1))).unwrap_err();
    assert!(fault.is(Kind::Refused) && fault.what.contains("1.1.1, which has run here"));
    // Nor where it isn't known what ran.
    assert!(newest(&world, &State::default()).is_err());
    // A first install has nothing that ran, but this program is of a release.
    let machine = world.machine();
    let of = |own| Releases {
        own,
        ..Releases::new(&machine, Source::Ours)
    };
    assert!(of(v(1, 0)).newest(None, false).is_ok());
    assert!(of(v(1, 1)).newest(None, false).is_err());
    assert!(of(v(1, 1)).newest(Some(&ran(v(0, 0))), false).is_err());
    // After a rollback none is fetched, unless its owner says so.
    let held = State {
        held: Some(Hold {
            since: Moment(1_798_812_192),
            from: v(1, 0),
        }),
        ..ran(v(1, 0))
    };
    let releases = of(v(0, 0));
    let before = world.steps().len();
    let fault = releases.newest(Some(&held), false).unwrap_err();
    assert!(fault.is(Kind::Refused) && fault.what.contains("--newest"));
    assert_eq!(world.steps().len(), before);
    assert!(releases.newest(Some(&held), true).is_ok());
    // To go back is another thing, and only to what ran.
    world.with(|w| MadeUpRelease::new(v(0, 5)).publish(w));
    assert!(releases.to_go_back(&held, v(0, 5)).is_ok());
    assert!(releases.to_go_back(&held, v(2, 0)).is_err());
    // One that answers for another is none.
    world.with(|w| {
        for (name, data) in MadeUpRelease::new(v(0, 4)).all() {
            w.pages.insert(address(v(0, 6), &name), Page::of(&data));
        }
    });
    assert!(releases.to_go_back(&held, v(0, 6)).is_err());
}

#[test]
fn a_download_goes_on_where_it_broke_off_and_ends() {
    let world = page(&MadeUpRelease::new(v(1, 0)));
    let breaks = |after| {
        world.with(|w| {
            w.pages
                .values_mut()
                .for_each(|page| page.breaks_after = after)
        });
        newest(&world, &ran(v(0, 0)))
    };
    assert!(breaks(Some(100)).is_ok());
    // One that brings nothing isn't tried again, nor any for ever.
    assert!(breaks(Some(0)).unwrap_err().is(Kind::Cut));
    assert!(breaks(Some(1)).unwrap_err().is(Kind::Cut));
    assert!(breaks(None).is_ok());
    // A page that never ends.
    world.with(|w| {
        let page = w.pages.get_mut(&newest_address(SUMS)).unwrap();
        page.body = vec![b'a'; SMALL as usize + 1];
    });
    assert!(newest(&world, &ran(v(0, 0))).unwrap_err().is(Kind::Damaged));
    world.with(|w| w.pages.clear());
    assert!(newest(&world, &ran(v(0, 0))).unwrap_err().is(Kind::Away));
}

#[test]
fn another_place_is_named_by_one_setting_and_checked_too() {
    let of = |value: &str| {
        let value = Secret::new(value.to_string());
        Source::of(&BTreeMap::from([(SETTING.to_string(), value)]))
    };
    assert_eq!(Source::of(&BTreeMap::new()), Ok(Source::Ours));
    assert_eq!(of(""), Ok(Source::Ours));
    assert_eq!(of("/root/moose"), Ok(Source::Folder("/root/moose".into())));
    assert_eq!(
        of("built:/src/deploy"),
        Ok(Source::Built("/src/deploy".into()))
    );
    assert_eq!(
        of("https://x.example/a/"),
        Ok(Source::Page("https://x.example/a".into()))
    );
    for wrong in [
        "moose",
        "./moose",
        "built:",
        "built:moose",
        "ftp://x",
        "https://",
        "https://a b",
        "https://me:pass@x.example",
        "file:///etc",
    ] {
        let fault = of(wrong).unwrap_err();
        assert!(!fault.what.contains("pass"), "{wrong}");
    }

    let world = MadeUp::new();
    let release = MadeUpRelease::new(v(1, 0));
    let folder = Path::new("/root/moose");
    world.with(|w| {
        for (name, data) in release.all() {
            w.disk.set(&folder.join(name), &data);
        }
        w.disk.set(Path::new("/src/deploy/compose.yaml"), b"mine");
    });
    let machine = world.machine();
    let named = releases(&machine, Source::Folder(folder.into()));
    let got = named.newest(None, false).unwrap();
    assert!(named.bytes(&got, "compose.yaml").is_ok() && named.built("compose.yaml").is_err());
    world.with(|w| w.disk.set(&folder.join("compose.yaml"), b"mine"));
    assert!(named.bytes(&got, "compose.yaml").is_err());
    world.with(|w| {
        w.disk
            .remove(&folder.join(signature::FILES[0]), false)
            .unwrap()
    });
    assert!(named.newest(None, false).is_err());
    // A build of the owner's own is never one of these, nor the other way.
    let built = releases(&machine, Source::Built("/src/deploy".into()));
    assert!(
        built
            .newest(None, false)
            .unwrap_err()
            .what
            .contains(SETTING)
    );
    assert_eq!(built.built("compose.yaml").unwrap(), b"mine");
}

#[test]
fn an_image_that_lost_power_broke_is_loaded_again_and_needs_room() {
    let release = MadeUpRelease::new(v(1, 0));
    let world = page(&release);
    world.with(|w| image_says(w, v(1, 0)));
    let machine = world.machine();
    let releases = releases(&machine, Source::Ours);
    let got = releases.newest(None, false).unwrap();
    let name = releases.image(&got).unwrap();
    assert_eq!(name, "moose-release:1.1.0");
    world.with(|w| {
        let image = w.docker.images.get_mut("id-1.1.0").unwrap();
        assert!(image.kept && image.whole);
        // A set has a name for it too.
        image.names.insert("moose-set:4".into());
        image.whole = false;
    });
    releases.image(&got).unwrap();
    world.with(|w| {
        let image = &w.docker.images["id-1.1.0"];
        assert!(image.whole && image.kept && image.names.contains("moose-set:4"));
        w.docker.add_image("id-old", "moose-release:1.0.0");
        w.docker.add_image("id-pg", "postgres:18");
    });
    releases.drop_images(&[v(1, 0)]).unwrap();
    world.with(|w| {
        let left: Vec<&String> = w.docker.images.keys().collect();
        assert_eq!(left, ["id-1.1.0", "id-pg"]);
        w.docker.images.clear();
        w.disk.size = 1 << 30;
    });
    assert!(releases.image(&got).unwrap_err().is(Kind::Full));
}

// ---- Waiting ----

/// A server of 1.0.0 that looks each night.
struct Nights {
    world: MadeUp,
    wait: Wait,
    /// The newest on the page, which the next one goes on from.
    last: std::cell::RefCell<Option<MadeUpRelease>>,
}

impl Nights {
    fn new(state: State) -> Nights {
        let world = MadeUp::new();
        world
            .run(|machine| {
                let lock = locks::take_now(machine, "a test").unwrap();
                Store::make(machine, &lock, state).unwrap();
            })
            .ended();
        Nights {
            world,
            wait: Wait {
                days: 3,
                asked: false,
            },
            last: Default::default(),
        }
    }
    fn state(&self) -> State {
        crate::state::read(&self.world.machine()).unwrap()
    }
    fn write(&self, change: impl FnOnce(&mut State)) {
        let machine = self.world.machine();
        let lock = locks::take_now(&machine, "a test").unwrap();
        Store::open(&machine, &lock).unwrap().write(change).unwrap();
    }
    fn look(&self) -> bool {
        let machine = self.world.machine();
        let lock = locks::take_now(&machine, "a test").unwrap();
        let mut store = Store::open(&machine, &lock).unwrap();
        releases(&machine, Source::Ours).look(&mut store).unwrap()
    }
    /// What installs itself now.
    fn due(&self) -> Option<Version> {
        let machine = self.world.machine();
        let releases = releases(&machine, Source::Ours);
        let release = releases.waited(&self.state(), &self.wait).unwrap();
        release.map(|release| release.version())
    }
    /// A day goes by, then it looks. What installs itself then?
    fn night(&self) -> Option<Version> {
        self.world.with(|w| w.pass(Duration::from_secs(DAY)));
        self.look();
        self.due()
    }
    fn pass(&self, nights: u32) {
        for _ in 0..nights {
            self.night();
        }
    }
    fn waited(&self, version: Version) -> Option<u64> {
        let state = self.state();
        let seen = state.seen.iter().find(|seen| seen.version == version);
        seen.map(|seen| seen.waited)
    }
    /// As the next one after the newest there, unless it is that one.
    fn publish(&self, release: &MadeUpRelease) {
        let mut last = self.last.borrow_mut();
        let release = match last.take() {
            Some(before) if before.version != release.version => release.clone().after(&before),
            _ => release.clone(),
        };
        self.publish_as_it_is(&release);
        *last = Some(release);
    }
    fn publish_as_it_is(&self, release: &MadeUpRelease) {
        self.world.with(|w| release.publish_newest(w));
    }
    fn hides(&self) -> Option<Version> {
        self.state().history.hides.map(|hides| hides.version)
    }
}

#[test]
fn a_version_waits_three_nights_by_what_this_machine_saw() {
    let nights = Nights::new(ran(v(0, 0)));
    let release = MadeUpRelease::new(v(1, 0));
    nights.publish(&release);
    assert_eq!((nights.night(), nights.waited(v(1, 0))), (None, Some(0)));
    assert_eq!((nights.night(), nights.night()), (None, None));
    assert_eq!(nights.night(), Some(v(1, 0)));
    // Withdrawn it is let go, and starts anew when it comes back.
    nights.world.with(|w| release.withdraw(w));
    assert_eq!((nights.due(), nights.night()), (None, None));
    nights.publish(&release);
    nights.look();
    assert_eq!((nights.due(), nights.waited(v(1, 0))), (None, Some(0)));
    // Other files under the same version are another release, which hides this.
    nights.pass(3);
    assert_eq!(nights.due(), Some(v(1, 0)));
    let mut other = release.clone();
    other.files.insert("compose.yaml".into(), b"other".to_vec());
    nights.publish(&other);
    assert_eq!((nights.due(), nights.night()), (None, None));
    assert_eq!(
        (nights.waited(v(1, 0)), nights.hides()),
        (None, Some(v(1, 0)))
    );
    nights.publish(&release);
    nights.look();
    assert_eq!((nights.waited(v(1, 0)), nights.hides()), (Some(0), None));
    // A false one is let go and not noted.
    let other = MadeUpRelease {
        key: SigningKey::from_bytes(&[8; 32]),
        ..other
    };
    nights.publish(&other);
    nights.look();
    assert!(nights.state().seen.is_empty());
}

#[test]
fn with_a_release_each_day_each_gets_its_turn() {
    for days in [3, 30] {
        let mut nights = Nights::new(ran(v(0, 0)));
        nights.wait.days = days;
        let first = (1..60).find_map(|day| {
            nights.publish(&MadeUpRelease::new(v(1, day)));
            nights.night().map(|version| (version, u64::from(day)))
        });
        // The one first seen so many days ago, and then the next one.
        assert_eq!(first, Some((v(1, 1), days + 1)), "{days} days");
        nights.write(|s| updated(s, v(1, 1)));
        assert_eq!(nights.night(), Some(v(1, 2)), "{days} days");
    }
}

#[test]
fn without_an_answer_no_time_counts() {
    let nights = Nights::new(ran(v(0, 0)));
    nights.publish(&MadeUpRelease::new(v(1, 0)));
    nights.pass(3);
    assert_eq!(nights.waited(v(1, 0)), Some(2 * DAY));
    let pages = nights.world.with(|w| std::mem::take(&mut w.pages));
    assert_eq!(
        (nights.night(), nights.waited(v(1, 0))),
        (None, Some(2 * DAY))
    );
    let since = nights.state().look.no_answer;
    assert!(since.is_some());
    nights.night();
    assert_eq!(nights.state().look.no_answer, since);
    nights.world.with(|w| w.pages = pages);
    nights.look();
    assert_eq!(nights.state().look.no_answer, None);
    assert_eq!(nights.night(), Some(v(1, 0)));
    // A page that fails, or is another's, says nothing of the release either.
    let name = address(v(1, 0), SUMS);
    nights
        .world
        .with(|w| w.pages.get_mut(&name).unwrap().code = 500);
    assert!(!nights.look() && nights.waited(v(1, 0)).is_some());
}

#[test]
fn urgent_ones_wait_a_day_and_asked_for_ones_half_of_it() {
    let mut nights = Nights::new(ran(v(0, 0)));
    nights.publish(&MadeUpRelease::new(v(1, 0)).saying("urgent yes"));
    assert_eq!((nights.night(), nights.night()), (None, Some(v(1, 0))));
    nights.publish(&MadeUpRelease::new(v(1, 1)));
    nights.write(|s| {
        s.auto_update = Some(false);
        s.seen.clear();
    });
    nights.look();
    nights.wait.asked = true;
    assert_eq!(nights.due(), None);
    nights.world.with(|w| w.pass(Duration::from_secs(DAY / 2)));
    assert_eq!(nights.due(), Some(v(1, 1)));
    nights.wait.asked = false;
    assert_eq!(nights.due(), None);
}

#[test]
fn none_is_tried_that_ran_failed_or_is_held_back() {
    let nights = Nights::new(ran(v(0, 0)));
    for patch in [1, 3] {
        nights.publish(&MadeUpRelease::new(v(1, patch)));
        nights.look();
    }
    nights.pass(3);
    assert_eq!(nights.due(), Some(v(1, 3)));
    nights.write(|s| failed(s, v(1, 1)));
    assert_eq!(nights.due(), Some(v(1, 3)));
    nights.write(|s| failed(s, v(1, 3)));
    nights.write(|s| failed(s, v(1, 1)));
    assert_eq!(nights.due(), None);
    nights.write(|s| s.update_failed = None);
    let held = Hold {
        since: Moment(0),
        from: v(1, 3),
    };
    nights.write(|s| s.held = Some(held));
    assert_eq!(nights.due(), None);
    nights.write(|s| updated(s, v(1, 3)));
    let state = nights.state();
    assert!(state.seen.is_empty() && state.held.is_none());
    assert_eq!(state.newest_ran, Some(v(1, 3)));
    nights.look();
    assert!(nights.state().seen.is_empty());
}

#[test]
fn no_clock_that_is_set_shortens_a_wait() {
    // The clock and the uptime go on by so much, over a start or not.
    for (clock, up, starts, counts) in [
        (365 * DAY as i64, 60, false, 60),
        (-(365 * DAY as i64), 60, false, 60),
        (60, -60, false, 0),
        (3_600, 0, true, 3_600),
        (365 * DAY as i64, 0, true, DAY),
        (-(365 * DAY as i64), 0, true, 0),
    ] {
        let nights = Nights::new(ran(v(0, 0)));
        nights.publish(&MadeUpRelease::new(v(1, 0)));
        nights.look();
        nights.world.with(|w| {
            w.now = Moment(w.now.0 + clock);
            w.up = w.up.saturating_add_signed(up);
            w.boots += u32::from(starts);
        });
        nights.look();
        assert_eq!(
            nights.waited(v(1, 0)),
            Some(counts),
            "{clock} {up} {starts}"
        );
    }
}

#[test]
fn the_days_to_wait_are_a_setting_from_1_to_30() {
    let of = |value: &str| {
        let value = Secret::new(value.to_string());
        Wait::of(
            &BTreeMap::from([("MOOSE_UPDATE_DAYS".into(), value)]),
            false,
        )
        .days
    };
    assert_eq!((of("1"), of("7"), of("30")), (1, 7, 30));
    for wrong in ["0", "31", "x", "3.5", "", "+5", "-1"] {
        assert_eq!(of(wrong), 3, "{wrong}");
    }
}

#[test]
fn the_owner_is_told_what_comes_and_since_when_none_did() {
    let nights = Nights::new(ran(v(0, 0)));
    nights.publish(&MadeUpRelease::new(v(1, 0)));
    nights.look();
    let look = nights.state().look;
    assert_eq!(look.newest, Some(v(1, 0)));
    assert_eq!(look.date.as_deref(), Some("2027-01-02"));
    assert!(look.behind.is_some() && look.asked.is_some());
    let offers = offers(&nights.world.machine(), &nights.state(), &nights.wait).unwrap();
    assert_eq!((offers.len(), offers[0].lacks), (1, 3 * DAY));
    // Another version doesn't begin that anew.
    nights.publish(&MadeUpRelease::new(v(1, 1)));
    nights.night();
    assert_eq!(nights.state().look.behind, look.behind);
    nights.write(|s| s.auto_update = Some(false));
    nights.look();
    assert_eq!(nights.state().look.behind, None);
}

#[test]
fn a_new_program_has_to_start_and_be_what_it_says() {
    for (program, why) in [
        ("broken", "doesn't start"),
        ("moose-host 1.9.9", "says it is 1.9.9"),
    ] {
        let mut release = MadeUpRelease::new(v(1, 0));
        release
            .files
            .insert(super::program::PROGRAM.into(), program.into());
        let world = page(&release);
        let places = Places::default();
        world.with(|w| w.disk.set(&places.program(), b"moose-host 1.0.0"));
        let end = world.run(|machine| {
            let releases = releases(machine, Source::Ours);
            let got = releases.newest(None, false).unwrap();
            let lock = locks::take_now(machine, "an update").unwrap();
            releases.hand_over(&got, &[], lock).err().unwrap()
        });
        let End::Ended(fault) = end else {
            panic!("it went on as {program}")
        };
        assert!(fault.what.contains(why), "{fault}");
        world.with(|w| {
            assert_eq!(w.disk.text(&places.program()).unwrap(), "moose-host 1.0.0");
            assert!(!w.disk.is_there(&places.bin().join("moose-host.new")));
        });
    }
}

#[test]
fn a_program_that_is_of_the_release_stays_and_none_goes_back() {
    let world = page(&MadeUpRelease::new(v(1, 0)));
    world.with(|w| {
        w.disk
            .set(&Places::default().program(), b"moose-host 1.1.0");
        MadeUpRelease::new(v(0, 5)).publish(w);
    });
    world
        .run(|machine| {
            let releases = Releases {
                own: v(1, 0),
                ..Releases::new(machine, Source::Ours)
            };
            let got = releases.newest(None, false).unwrap();
            let lock = locks::take_now(machine, "an update").unwrap();
            let lock = releases.hand_over(&got, &[], lock).unwrap();
            let old = releases.to_go_back(&ran(v(1, 0)), v(0, 5)).unwrap();
            assert!(releases.hand_over(&old, &[], lock).is_err());
            // Nobody handed this one anything.
            assert!(releases.taken_over().unwrap().is_none());
        })
        .ended();
}

#[test]
fn what_is_handed_over_is_checked_again() {
    let next = Places::default().next();
    let new = Places::default().bin().join("moose-host.new");
    for changed in [
        next.join(SUMS),
        next.join(signature::FILES[0]),
        next.join(NOTICE),
        next.join(history::LIST),
        new,
    ] {
        let world = page(&MadeUpRelease::new(v(1, 0)));
        let end = world.run(|machine| {
            let releases = releases(machine, Source::Ours);
            let got = releases.newest(None, false).unwrap();
            let lock = locks::take_now(machine, "an update").unwrap();
            releases.hand_over(&got, &["update".into()], lock).err()
        });
        assert!(matches!(end, End::Became { args, .. } if args == ["update"]));
        world.with(|w| {
            let mut data = w.disk.get(&changed).unwrap();
            data[0] ^= 1;
            w.disk.set(&changed, &data);
        });
        let taken = world.run(|machine| {
            let releases = Releases {
                own: v(1, 0),
                ..Releases::new(machine, Source::Ours)
            };
            releases.taken_over().map(drop)
        });
        assert!(taken.ended().is_err(), "{}", changed.display());
        world.with(|w| assert!(!w.disk.is_there(&Places::default().program())));
    }
}

#[test]
fn age_takes_its_two_programs_and_nothing_else() {
    let release = MadeUpRelease::new(v(1, 0));
    let places = Places::default();
    for (age, works) in [
        (release.files[super::program::AGE].clone(), true),
        (
            made_up::tar(&[("age", "a"), ("age-keygen", "broken")]),
            false,
        ),
        (made_up::tar(&[("age", "a")]), false),
        (made_up::tar(&[("../age", "a")]), false),
    ] {
        let mut release = release.clone();
        release.files.insert(super::program::AGE.into(), age);
        let world = page(&release);
        world.with(|w| {
            w.disk.set(&places.age(), b"old");
            w.disk.set(&places.age_keygen(), b"old");
        });
        let machine = world.machine();
        let releases = releases(&machine, Source::Ours);
        let got = releases.newest(None, false).unwrap();
        assert_eq!(releases.renew_age(&got).is_ok(), works);
        world.with(|w| {
            let age = w.disk.text(&places.age()).unwrap();
            assert_eq!(age == "age of 1.1.0", works, "{age}");
            assert_eq!(w.disk.look(&places.age_keygen()).unwrap().mode & 0o22, 0);
            assert_eq!(w.disk.below(&places.bin()).len(), 2);
            assert!(!w.disk.is_there(&places.next()));
        });
    }
}

#[test]
fn updating_by_itself_is_turned_on_and_off() {
    let nights = Nights::new(State::default());
    let machine = nights.world.machine();
    let run = |on: &str| crate::commands::main(&machine, &["auto-update".into(), on.into()]);
    assert_eq!(run("on"), Exit::Done);
    assert_eq!(nights.state().auto_update, Some(true));
    assert_eq!(run("off"), Exit::Done);
    assert_eq!(nights.state().auto_update, Some(false));
    let env = Places::default().env();
    nights
        .world
        .with(|w| w.disk.set(&env, b"MOOSE_SOURCE=built:/src/deploy\n"));
    assert_eq!(run("on"), Exit::NotDone);
    assert_eq!(nights.state().auto_update, Some(false));
}

// ---- The list of all releases ----

/// 1.1.0, 1.2.0 and so on, each after the one before.
fn line_of(many: u32) -> Vec<MadeUpRelease> {
    let mut all: Vec<MadeUpRelease> = Vec::new();
    for minor in 1..=many {
        let next = MadeUpRelease::new(v(minor, 0));
        let next = match all.last() {
            Some(before) => next.after(before),
            None => next,
        };
        all.push(next);
    }
    all
}

/// Another release under the same version, by the same key.
fn made_for_one(release: &MadeUpRelease) -> MadeUpRelease {
    let mut other = release.clone();
    other.files.insert("compose.yaml".into(), b"false".to_vec());
    other
}

fn names_all_before(release: &MadeUpRelease) -> State {
    let world = page(release);
    let got = newest(&world, &ran(v(0, 0))).unwrap();
    let mut state = ran(v(0, 0));
    taken(&mut state, &got);
    state
}

#[test]
fn log_goes_on_from_what_was_seen() {
    let all = line_of(5);
    // Never seen one: a first install, or a first release with a list.
    for release in [&all[0], &all[4]] {
        assert!(newest(&page(release), &ran(v(0, 0))).is_ok());
        assert!(
            releases(&page(release).machine(), Source::Ours)
                .newest(None, false)
                .is_ok()
        );
    }
    // A backup of a while ago, or a machine that was off, and the same again.
    let seen = names_all_before(&all[1]);
    for release in &all[1..] {
        assert!(newest(&page(release), &seen).is_ok(), "{}", release.version);
    }
    // The newest was taken back before it ran here: the one before is a good one.
    let seen = names_all_before(&all[4]);
    assert!(newest(&page(&all[3]), &seen).is_ok());
}

#[test]
fn log_that_forks_is_refused() {
    let all = line_of(4);
    let seen = names_all_before(&all[1]);
    let other = made_for_one(&all[1]);
    let after = MadeUpRelease::new(v(3, 0)).after(&other);
    for release in [other, after] {
        let fault = newest(&page(&release), &seen).unwrap_err();
        assert!(fault.is(Kind::Refused), "{fault}");
        let known = seen.history.known.as_ref().unwrap();
        let here = known.hashes.last().unwrap();
        assert!(
            fault.what.contains("hides another") && fault.what.contains(here),
            "{fault}"
        );
    }
}

#[test]
fn log_cut_short_is_refused() {
    let all = line_of(4);
    let seen = names_all_before(&all[3]);
    // Newer than all that was seen, and silent about some of it.
    for before in &all[..3] {
        let short = MadeUpRelease::new(v(9, 0)).after(before);
        assert!(newest(&page(&short), &seen).unwrap_err().is(Kind::Refused));
    }
    assert!(newest(&page(&MadeUpRelease::new(v(9, 0))), &seen).is_err());
    // Or about all of it, or not telling the truth of its own list.
    let mut none = MadeUpRelease::new(v(9, 0));
    none.list = None;
    assert!(newest(&page(&none), &seen).unwrap_err().is(Kind::Refused));
    assert!(newest(&page(&none), &ran(v(0, 0))).is_err());
    let world = page(&all[3]);
    world.with(|w| {
        let list = all[1].list.clone().unwrap().into_bytes();
        w.pages
            .get_mut(&newest_address(history::LIST))
            .unwrap()
            .body = list;
    });
    assert!(newest(&world, &seen).unwrap_err().is(Kind::Damaged));
}

#[test]
fn a_false_release_waits_for_nothing_and_its_owner_is_told_once() {
    let nights = Nights::new(ran(v(0, 0)));
    let all = line_of(3);
    nights.publish_as_it_is(&all[0]);
    nights.look();
    let false_one = MadeUpRelease::new(v(2, 0)).after(&made_for_one(&all[0]));
    nights.publish_as_it_is(&false_one);
    nights.look();
    assert_eq!(
        (nights.hides(), nights.waited(v(2, 0))),
        (Some(v(2, 0)), None)
    );
    let state = nights.state();
    assert_eq!(state.look.newest, Some(v(1, 0)));
    assert!(state.say.unwrap().contains("hides another"));
    assert_eq!(warnings(&nights.state(), Moment(0)).len(), 1);
    nights.write(|s| s.say = None);
    nights.look();
    assert!(nights.state().say.is_none());
    // No page that doesn't answer makes it good, and the true one does.
    let pages = nights.world.with(|w| std::mem::take(&mut w.pages));
    nights.look();
    assert!(nights.hides().is_some());
    nights.world.with(|w| w.pages = pages);
    nights.publish_as_it_is(&all[1]);
    nights.look();
    assert_eq!((nights.hides(), nights.waited(v(2, 0))), (None, Some(0)));
}

#[test]
fn release_missing_from_the_public_log_warns() {
    /// What runs here, what the page shows each night, the night it is told.
    type Case<'a> = (
        &'a str,
        &'a MadeUpRelease,
        Vec<Option<&'a MadeUpRelease>>,
        Option<usize>,
    );
    let all = line_of(4);
    let other = made_for_one(&all[1]);
    let cases: [Case; 6] = [
        ("the newest", &all[1], vec![Some(&all[1]); 12], None),
        ("an older one", &all[1], vec![Some(&all[3]); 12], None),
        (
            "made for it alone",
            &other,
            vec![Some(&all[2]); 12],
            Some(7),
        ),
        ("no answer", &other, vec![None; 12], None),
        (
            "taken back for good",
            &all[1],
            vec![Some(&all[0]); 12],
            Some(7),
        ),
        (
            "taken back, and the next one soon after",
            &all[1],
            [vec![Some(&all[0]); 5], vec![Some(&all[2]); 7]].concat(),
            None,
        ),
    ];
    for (what, runs, shown, expected) in cases {
        let nights = Nights::new(names_all_before(runs));
        nights.write(|s| updated(s, runs.version));
        let mut told = None;
        for (night, shown) in shown.into_iter().enumerate() {
            nights.world.with(|w| w.pages.clear());
            if let Some(release) = shown {
                nights.publish_as_it_is(release);
            }
            nights.night();
            let state = nights.state();
            let now = nights.world.machine().clock.now();
            let warns = warnings(&state, now)
                .iter()
                .any(|text| text.contains("isn't among"));
            if warns && told.is_none() {
                assert!(state.say.unwrap().contains("isn't among"), "{what}");
                told = Some(night);
            }
            assert_eq!(warns, told.is_some(), "{what}, night {night}");
        }
        assert_eq!(told, expected, "{what}");
    }
}

#[test]
fn what_runs_is_known_by_how_it_came() {
    let release = &line_of(1)[0];
    let sum = Some(Sum::of(&release.all()[SUMS]).sha256);
    let runs = |state: &State| state.history.runs.clone().unwrap().sha256;
    // By the owner's word, at night, or in a way that nothing is known of.
    let mut state = names_all_before(release);
    updated(&mut state, release.version);
    assert_eq!(runs(&state), sum);
    updated(&mut state, release.version);
    assert_eq!(runs(&state), sum);
    let nights = Nights::new(ran(v(0, 0)));
    nights.publish_as_it_is(release);
    nights.look();
    nights.write(|s| updated(s, release.version));
    assert_eq!(runs(&nights.state()), sum);
    updated(&mut state, v(2, 0));
    assert_eq!(runs(&state), None);
}

#[test]
fn an_owner_sees_what_is_known_and_can_begin_anew() {
    let nights = Nights::new(ran(v(0, 0)));
    let machine = nights.world.machine();
    let run = |typed: &[&str]| {
        let typed: Vec<String> = typed.iter().map(|word| word.to_string()).collect();
        let exit = crate::commands::main(&machine, &typed);
        (exit, nights.world.with(|w| w.terminal.said.join("\n")))
    };
    assert!(run(&["releases"]).1.contains("hasn't seen"));
    let all = line_of(2);
    nights.publish_as_it_is(&made_for_one(&all[0]));
    nights.look();
    let here = nights.state().history.known.unwrap().hashes.pop().unwrap();
    assert!(run(&["releases"]).1.contains(&here));
    nights.publish_as_it_is(&all[1]);
    nights.look();
    assert_eq!(nights.hides(), Some(v(2, 0)));
    assert_eq!(run(&["releases", "forget"]).0, Exit::Done);
    nights.look();
    assert_eq!((nights.hides(), nights.waited(v(2, 0))), (None, Some(0)));
}

// ---- A second key ----

/// A server that wants both.
fn wants_both(machine: &Machine) -> Releases<'_> {
    Releases {
        trust: Ok(made_up::trust_in_both()),
        ..releases(machine, Source::Ours)
    }
}

fn by_both(release: MadeUpRelease) -> MadeUpRelease {
    MadeUpRelease {
        second: Some(made_up::second_key()),
        ..release
    }
}

#[test]
fn one_signature_is_not_enough() {
    let release = MadeUpRelease::new(v(1, 0));
    let taken = |release: &MadeUpRelease| {
        let world = page(release);
        let machine = world.machine();
        wants_both(&machine).newest(Some(&ran(v(0, 0))), false)
    };
    assert!(taken(&by_both(release.clone())).is_ok());
    assert!(taken(&release).is_err());
    let stranger = SigningKey::from_bytes(&[8; 32]);
    let second = made_up::second_key();
    for (key, second) in [
        (made_up::key(), stranger.clone()),
        (stranger, second.clone()),
        (made_up::key(), made_up::key()),
        (second.clone(), second),
    ] {
        let release = MadeUpRelease {
            key,
            second: Some(second),
            ..release.clone()
        };
        assert!(taken(&release).unwrap_err().is(Kind::Refused));
    }
    // One who wants one only takes what both signed.
    assert!(newest(&page(&by_both(release)), &ran(v(0, 0))).is_ok());
}

#[test]
fn a_server_goes_back_to_a_release_from_before_the_second_key() {
    let all = line_of(2);
    let state = State {
        newest_ran: Some(v(2, 0)),
        ..names_all_before(&all[1])
    };
    let back = |release: &MadeUpRelease, state: &State| {
        let world = page(release);
        let machine = world.machine();
        wants_both(&machine)
            .to_go_back(state, release.version)
            .map(drop)
    };
    assert_eq!(back(&all[0], &state), Ok(()));
    // Not to one that only whoever has one of the keys vouches for.
    assert!(
        back(&made_for_one(&all[0]), &state)
            .unwrap_err()
            .is(Kind::Refused)
    );
    let forgot = State {
        history: Default::default(),
        ..state
    };
    assert!(back(&all[0], &forgot).is_err());
}

#[test]
fn the_program_that_brings_the_second_key_gets_what_the_one_before_left_out() {
    let release = by_both(MadeUpRelease::new(v(1, 0)));
    for (release, works) in [
        (release.clone(), true),
        (
            MadeUpRelease {
                second: None,
                ..release
            },
            false,
        ),
    ] {
        let world = page(&release);
        let end = world.run(|machine| {
            let releases = releases(machine, Source::Ours);
            let got = releases.newest(None, false).unwrap();
            let lock = locks::take_now(machine, "an update").unwrap();
            releases.hand_over(&got, &["update".into()], lock).err()
        });
        assert!(matches!(end, End::Became { .. }));
        let taken = world.run(|machine| {
            let releases = Releases {
                own: v(1, 0),
                ..wants_both(machine)
            };
            releases.taken_over().map(|both| both.is_some())
        });
        assert_eq!(taken.ended().ok(), works.then_some(true));
    }
}
