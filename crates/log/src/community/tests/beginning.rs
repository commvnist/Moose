//! Who can say that a log counts from here on, of what, and who can't
//! ([`super::super::beginning`]).

use super::super::beginning::{KNOWN_IN_ONE, beginnings};
use super::*;
use crate::community::{MAX_ENTRY_BYTES, Word};
use moose_identity::testing::adding;

/// A community whose server was put back: `here` is the log as somebody knows
/// it, `there` the one that went on.
struct Put {
    owner: Person,
    mallory: Person,
    dave: Person,
    parted: u64,
    both: usize,
    here: Log,
    there: Log,
}

impl Put {
    /// Mallory, an administrator, was banned in what the server lost.
    fn back() -> Self {
        let [owner, mallory, dave] = [(); 3].map(|()| Person::new());
        let mut log = Log::found(&owner);
        log.admit(&owner, &mallory);
        log.admit(&owner, &dave);
        let admins = log.by(&owner, role("Admins", Permissions::ALL)).sequence;
        log.by(&owner, set_roles(&mallory, &[admins]));
        let (mut here, mut there) = (log.clone(), log.clone());
        here.by(&owner, ban(&mallory));
        there.by(&mallory, channel("still here", 0));
        Self {
            owner,
            mallory,
            dave,
            parted: log.state.head_sequence,
            both: log.entries.len(),
            here,
            there,
        }
    }

    fn lost(&self) -> &[Signed] {
        &self.here.entries[self.both..]
    }

    /// What `who` would say, having known all of `here`.
    fn says(&self) -> Vec<PbChange> {
        let all = beginnings(self.parted, self.lost()).into_iter();
        all.map(PbChange::NewBeginning).collect()
    }

    /// What an app that holds `here` makes of the server's log.
    fn word(&self) -> Word {
        self.word_for(&self.here)
    }

    fn word_for(&self, here: &Log) -> Word {
        here.state
            .word_on(&self.there.state, &self.there.entries[self.both..])
    }

    fn first(&self) -> pb::NewBeginning {
        beginnings(self.parted, self.lost()).remove(0)
    }
}

fn since(since: pb::OwnerSince, put: &Put) -> PbChange {
    PbChange::NewBeginning(pb::NewBeginning {
        known_after: 0,
        known: Vec::new(),
        owner_since: Some(since),
        ..put.first()
    })
}

#[test]
fn the_owners_word_counts_for_whoever_knew_no_more_than_they_did() {
    let mut put = Put::back();
    assert_eq!(put.word(), Word::Nothing);
    // Dave's app was closed before the last change.
    let before = put.here.clone();
    put.here.by(&put.owner, channel("later", 0));
    for change in put.says() {
        put.there.by(&put.owner, change);
    }
    for here in [&put.here, &before] {
        let Word::Counts(begun) = put.word_for(here) else {
            panic!("{:?}", put.word_for(here));
        };
        assert_eq!((begun.by, begun.parted), (put.owner.id(), put.parted));
    }
    // It stays so as that log goes on.
    put.there.by(&put.dave, nickname(&put.dave));
    assert!(matches!(put.word(), Word::Counts(_)));
    assert!(put.there.state.is_replaced(&put.here.state.head_hash));
}

fn nickname(who: &Person) -> PbChange {
    PbChange::SetNickname(pb::SetNickname {
        member: who.id().to_vec(),
        nickname: PLACEHOLDER.into(),
        ..Default::default()
    })
}

#[test]
fn nobody_but_the_owner_begins_anew() {
    let mut put = Put::back();
    for change in put.says() {
        for who in [&put.mallory, &put.dave, &Person::new()] {
            let refused = put.there.clone().try_by(who, change.clone());
            assert!(refused.is_err());
        }
        // With the owner's name on it, and somebody else's signature.
        let mut entry = open_entry(&put.there.next(put.owner.signer(), change))
            .unwrap()
            .0;
        entry.author = put.owner.id().to_vec();
        let forged = put.mallory.device.sign(
            moose_crypto::keys::Purpose::CommunityEntry,
            entry.encode_to_vec(),
        );
        assert!(put.there.state.clone().apply(&forged).is_err());
    }
    // A log that its server went on with by other rules: an app that replays
    // it doesn't get past that entry.
    assert_eq!(put.word(), Word::Nothing);
    put.there.by(&put.dave, nickname(&put.dave));
    assert_eq!(put.word(), Word::Nothing);
}

/// The server was put back to when somebody owned the community who doesn't
/// any more: there they may say what they like.
#[test]
fn whoever_owned_it_before_is_not_the_owner() {
    let [founder, ada, dave] = [(); 3].map(|()| Person::new());
    let mut log = Log::found(&founder);
    log.admit(&founder, &ada);
    log.admit(&founder, &dave);
    let (both, parted) = (log.entries.len(), log.state.head_sequence);
    let mut here = log.clone();
    let offers = offer(&here, &founder, ada.id());
    here.by(&founder, offers);
    here.by(&ada, take_over(&founder));
    here.by(&ada, ban(&founder));
    let mut put = Put {
        owner: ada,
        mallory: founder,
        dave,
        parted,
        both,
        here,
        there: log,
    };
    let theirs = put.says();
    let mut by_founder = put.there.clone();
    for change in theirs.clone() {
        by_founder.by(&put.mallory, change);
    }
    let there = std::mem::replace(&mut put.there, by_founder);
    assert_eq!(put.word(), Word::NotTheOwner(put.mallory.id()));
    // An app that was away all the time follows it, and finds out by what
    // others know.
    let since = &put.there.entries[both..];
    assert!(put.there.state.misled_by(&put.here.state, parted, since));

    // Ada owns it there once they show what handed it to them.
    put.there = there;
    let shows = put.here.state.owner_since(&put.owner.id(), put.lost());
    let shows = shows.unwrap();
    let refused = put.there.clone().try_by(&put.owner, theirs[0].clone());
    assert!(refused.is_err(), "not before");
    put.there.by(&put.owner, self::since(shows, &put));
    assert_eq!(put.there.state.owner, put.owner.id());
    // That alone is no word on what was lost.
    assert_eq!(put.word(), Word::Nothing);
    for change in theirs {
        put.there.by(&put.owner, change);
    }
    assert!(matches!(put.word(), Word::Counts(_)));
    let since = &put.there.entries[both..];
    assert!(!put.there.state.misled_by(&put.here.state, parted, since));
    // So does an app that was closed while the founder still owned it: what
    // handed it on is in there.
    let mut early = put.here.clone();
    early.entries.truncate(both + 1);
    early.state = Community::replay(&early.entries).unwrap();
    assert_eq!(early.state.owner, put.mallory.id());
    assert!(matches!(put.word_for(&early), Word::Counts(_)));
}

/// What shows that somebody became the owner is for them, from the owner, of
/// one community, and for one offer.
#[test]
fn nobody_takes_the_community_by_what_was_handed_to_another() {
    let [owner, ada, mallory] = [(); 3].map(|()| Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &ada);
    log.admit(&owner, &mallory);
    let (both, parted) = (log.entries.len(), log.state.head_sequence);
    let mut here = log.clone();
    let offers = offer(&here, &owner, ada.id());
    here.by(&owner, offers);
    here.by(&ada, take_over(&owner));
    let put = Put {
        owner,
        mallory,
        dave: ada,
        parted,
        both,
        here,
        there: log,
    };
    let ada = &put.dave;
    let shows = put.here.state.owner_since(&ada.id(), put.lost()).unwrap();
    let tries = |who: &Person, log: &Log, shows: &pb::OwnerSince| {
        log.clone().try_by(who, since(shows.clone(), &put)).is_ok()
    };
    assert!(tries(ada, &put.there, &shows));
    assert!(!tries(&put.mallory, &put.there, &shows), "another's");

    // Mallory signs both parts.
    let mut theirs = put.there.clone();
    let order = pb::SetCommunity {
        offer_to: Some(put.mallory.id().to_vec()),
        ..match offer(&put.there, &put.owner, ada.id()) {
            PbChange::SetCommunity(c) => c,
            _ => unreachable!(),
        }
    };
    let forged = pb::OwnerSince {
        offer: Some(theirs.next(put.mallory.signer(), PbChange::SetCommunity(order.clone()))),
        taken: Some(sign_entry(
            put.mallory.signer(),
            put.parted + 2,
            None,
            2000,
            take_over(&put.owner),
        )),
    };
    assert!(!tries(&put.mallory, &put.there, &forged));
    // The owner's own key signs it, which Mallory got hold of, and not their
    // recovery key.
    let stolen = pb::OwnerSince {
        offer: Some(theirs.next(put.owner.signer(), PbChange::SetCommunity(order))),
        ..forged
    };
    assert!(!tries(&put.mallory, &put.there, &stolen));

    // Each half alone.
    for half in [
        pb::OwnerSince {
            taken: None,
            ..shows.clone()
        },
        pb::OwnerSince {
            offer: None,
            ..shows.clone()
        },
    ] {
        assert!(!tries(ada, &put.there, &half));
    }
    // Another community of the same owner.
    let first = open_entry(&put.there.entries[0]).unwrap().0;
    let first = sign_entry(put.owner.signer(), 0, None, 1500, first.change.unwrap());
    let mut other = Log {
        state: Community::found(&first).unwrap().0,
        entries: vec![first],
        time: 1500,
    };
    other.admit(&put.owner, ada);
    while other.state.head_sequence < put.parted {
        other.by(&put.owner, channel("more", 0));
    }
    assert!(!tries(ada, &other, &shows));
    // The offer was used up, or another was made since.
    let mut again = put.there.clone();
    again.by(ada, since(shows.clone(), &put));
    let back = offer(&again, ada, put.owner.id());
    again.by(ada, back);
    again.by(&put.owner, take_over(ada));
    assert!(!tries(ada, &again, &shows), "played again");
    let mut changed = put.there.clone();
    let offers = offer(&changed, &put.owner, put.mallory.id());
    changed.by(&put.owner, offers);
    assert!(!tries(ada, &changed, &shows));
    // Who isn't in there.
    let mut out = put.there.clone();
    out.by(&put.owner, kick(ada));
    assert!(!tries(ada, &out, &shows));
}

/// What an owner knows of an offer they took back in what was lost, the log
/// doesn't: it takes it, and an app that knows doesn't.
#[test]
fn an_offer_taken_back_hands_it_to_nobody_in_an_app_that_knows() {
    let mut put = Put::back();
    put.here = put.there.clone();
    put.here.entries.truncate(put.both);
    put.here.state = Community::replay(&put.here.entries).unwrap();
    let offers = offer(&put.here, &put.owner, put.mallory.id());
    put.here.by(&put.owner, offers);
    let offered = put.here.entries.last().unwrap().clone();
    put.here.by(&put.owner, take_back());
    let (last, head) = (put.here.state.head_sequence, put.here.state.head_hash);
    let taken = sign_entry(
        put.mallory.signer(),
        last,
        Some(head),
        put.here.time,
        take_over(&put.owner),
    );
    let shows = pb::OwnerSince {
        offer: Some(offered),
        taken: Some(taken),
    };
    let says = put.says();
    put.there.by(&put.mallory, since(shows, &put));
    for change in says {
        put.there.by(&put.mallory, change);
    }
    assert_eq!(put.word(), Word::NotTheOwner(put.mallory.id()));
}

/// Words said once, of another state, community or way on.
#[test]
fn a_word_is_for_one_log_and_one_state() {
    let mut put = Put::back();
    for change in put.says() {
        put.there.by(&put.owner, change);
    }
    let said = put.there.entries.last().unwrap().clone();
    assert!(matches!(put.word(), Word::Counts(_)));
    let first = put.there.clone();

    // The server goes back once more and plays the same entry again.
    put.there.entries.truncate(put.both);
    put.there.state = Community::replay(&put.there.entries).unwrap();
    put.there.by(&put.mallory, channel("another way on", 0));
    assert!(put.there.state.clone().apply(&said).is_err());
    assert_eq!(put.word(), Word::Nothing);

    // What was written after it isn't what the owner spoke of, nor is what
    // another community holds.
    put.there = first.clone();
    put.here.by(&put.owner, kick(&put.dave));
    assert_eq!(put.word(), Word::KnewLess(put.owner.id()));
    let other = Put::back();
    assert!(other.there.state.clone().apply(&said).is_err());

    // The log that followed it is put back in its turn: what the owner said
    // before stands where the two are one, and says nothing of this.
    let (both, parted) = (first.entries.len(), first.state.head_sequence);
    let (mut here, mut there) = (first.clone(), first);
    here.by(&put.owner, kick(&put.dave));
    there.by(&put.dave, nickname(&put.dave));
    let mut again = Put {
        both,
        parted,
        here,
        there,
        ..put
    };
    assert_eq!(again.word(), Word::Nothing);
    for change in again.says() {
        again.there.by(&again.owner, change);
    }
    assert!(matches!(again.word(), Word::Counts(_)));
}

/// Put back to before the owner last started over: an app that knows that
/// log follows, and so does one that still holds what it replaced.
#[test]
fn starting_over_twice_counts_for_what_was_replaced_before() {
    let mut put = Put::back();
    for change in put.says() {
        put.there.by(&put.owner, change);
    }
    let old = put.here.clone();
    let mut put = Put {
        here: put.there.clone(),
        there: {
            let mut log = old.clone();
            log.entries.truncate(put.both);
            log.state = Community::replay(&log.entries).unwrap();
            log.by(&put.dave, nickname(&put.dave));
            log
        },
        ..put
    };
    for change in put.says() {
        put.there.by(&put.owner, change);
    }
    assert!(matches!(put.word(), Word::Counts(_)));
    assert!(matches!(put.word_for(&old), Word::Counts(_)));
}

/// A server, or an owner whose own app knows no better, leaves out what this
/// app knows: it isn't dropped unsaid.
#[test]
fn what_the_owner_did_not_know_is_not_dropped() {
    let mut put = Put::back();
    let knows = put.here.clone();
    // What they name ends before it.
    put.here.by(&put.owner, kick(&put.dave));
    let full = std::mem::replace(&mut put.here, knows.clone());
    for change in put.says() {
        put.there.by(&put.owner, change);
    }
    assert!(matches!(put.word(), Word::Counts(_)));
    assert_eq!(put.word_for(&full), Word::KnewLess(put.owner.id()));
    // They say so again once they know.
    put.here = full;
    for change in put.says() {
        put.there.by(&put.owner, change);
    }
    assert!(matches!(put.word(), Word::Counts(_)));
    assert!(matches!(put.word_for(&knows), Word::Counts(_)));
}

#[test]
fn a_beginning_names_what_it_replaces_without_a_gap_in_what_it_says() {
    let mut put = Put::back();
    put.here.by(&put.owner, channel("more", 0));
    let good = put.first();
    let cases: [(&str, pb::NewBeginning); 8] = [
        (
            "no hash",
            pb::NewBeginning {
                replaces_hash: vec![1; 31],
                ..good.clone()
            },
        ),
        (
            "names nothing",
            pb::NewBeginning {
                known: Vec::new(),
                ..good.clone()
            },
        ),
        (
            "half a hash",
            pb::NewBeginning {
                known: good.known[1..].to_vec(),
                ..good.clone()
            },
        ),
        (
            "more than there were",
            pb::NewBeginning {
                known: [&good.known[..], &[7; 32]].concat(),
                ..good.clone()
            },
        ),
        (
            "another last one",
            pb::NewBeginning {
                replaces_hash: vec![9; 32],
                ..good.clone()
            },
        ),
        (
            "parts later than it is",
            pb::NewBeginning {
                parted_sequence: put.there.state.head_sequence + 1,
                replaces_sequence: put.there.state.head_sequence + 9,
                ..good.clone()
            },
        ),
        (
            "ends before it parts",
            pb::NewBeginning {
                replaces_sequence: put.parted - 1,
                ..good.clone()
            },
        ),
        (
            "too many at once",
            pb::NewBeginning {
                replaces_sequence: u64::MAX,
                known: vec![3; 32 * (KNOWN_IN_ONE + 1)],
                ..good.clone()
            },
        ),
    ];
    for (what, said) in cases {
        let tried = put
            .there
            .clone()
            .try_by(&put.owner, PbChange::NewBeginning(said));
        assert!(matches!(tried, Err(EntryError::Invalid(_))), "{what}");
    }
    put.there.by(&put.owner, PbChange::NewBeginning(good));
}

/// However much was lost, each statement fits an entry and all of it is
/// named.
#[test]
fn many_lost_entries_take_several_statements() {
    let mut put = Put::back();
    for n in 0..2 * KNOWN_IN_ONE {
        put.here.by(&put.owner, invite(&n.to_be_bytes(), 0, 0));
    }
    let mut early = put.here.clone();
    early.entries.truncate(put.both + 3);
    early.state = Community::replay(&early.entries).unwrap();
    let says = put.says();
    assert_eq!(says.len(), 3);
    for (n, change) in says.into_iter().enumerate() {
        put.there.by(&put.owner, change);
        assert!(put.there.entries.last().unwrap().body.len() <= MAX_ENTRY_BYTES);
        assert_eq!(matches!(put.word(), Word::Counts(_)), n == 2, "{n}");
        assert!(matches!(put.word_for(&early), Word::Counts(_)), "{n}");
    }
}

/// The owner lost every device and came back on another, which one of the two
/// logs doesn't know.
#[test]
fn an_owner_on_a_new_device_is_the_owner_on_both_sides() {
    let mut put = Put::back();
    let mut owner = put.owner.clone();
    owner.come_back();
    put.there.by(&owner, steps(&owner, 1));
    for change in put.says() {
        put.there.by(&owner, change);
    }
    assert!(matches!(put.word(), Word::Counts(_)), "{:?}", put.word());

    // Not where it came in by ways that they replaced in what was lost.
    let mut renewed = put.owner.clone();
    renewed.renew(&[]);
    let mut here = put.here.clone();
    here.by(&put.owner, steps(&renewed, 1));
    let said = beginnings(put.parted, &here.entries[put.both..]);
    let mut there = put.there.clone();
    for change in said {
        there.by(&owner, PbChange::NewBeginning(change));
    }
    let word = here.state.word_on(&there.state, &there.entries[put.both..]);
    assert_eq!(word, Word::NotTheOwner(owner.id()));

    // Mallory gives themself the owner's place by a recovery key of their own.
    let mut put = Put::back();
    let fake = SigningKey::generate();
    let owners = &put.owner;
    let step = owners.draft(&fake, Some(&put.mallory.password), |draft| {
        adding(draft, &fake, "phone", &put.mallory.secrets)
    });
    let refused = put
        .there
        .try_key(owners.by(&fake), account(owners, vec![step]));
    let no_way = EntryError::Steps(StepError::UnknownWay);
    assert_eq!(refused.unwrap_err(), no_way);
}

#[test]
fn either_of_two_says_it_in_a_conversation_and_only_the_owner_in_a_group() {
    for kind in [pb::SpaceKind::Direct, pb::SpaceKind::Group] {
        let [ada, ben] = [(); 2].map(|()| Person::new());
        let mut log = Log::found_kind(&ada, kind);
        log.by(&ada, invite_for(b"ben", &ben));
        log.by(&ben, join(&ben, b"ben"));
        let (both, parted) = (log.entries.len(), log.state.head_sequence);
        let mut here = log.clone();
        here.by(&ada, set_timer());
        let mut put = Put {
            owner: ada,
            mallory: ben,
            dave: Person::new(),
            parted,
            both,
            here,
            there: log,
        };
        let change = put.says().remove(0);
        assert!(put.there.clone().try_by(&put.dave, change.clone()).is_err());
        let said = put.there.try_by(&put.mallory, change);
        assert_eq!(said.is_ok(), kind == pb::SpaceKind::Direct, "{kind:?}");
        assert_eq!(
            matches!(put.word(), Word::Counts(_)),
            kind == pb::SpaceKind::Direct
        );
    }
}

fn set_timer() -> PbChange {
    PbChange::SetCommunity(pb::SetCommunity {
        message_timer_seconds: Some(3600),
        ..Default::default()
    })
}

/// The owner took a device off their account in what was lost, and the server
/// lists it again: what it signs there counts for nobody who knows.
#[test]
fn a_device_that_the_owner_took_off_begins_nothing_anew() {
    let mut put = Put::back();
    put.here.entries.truncate(put.both);
    put.here.state = Community::replay(&put.here.entries).unwrap();
    let (laptop, key) = (put.owner.device.public(), SigningKey::generate());
    let mut owner = put.owner.clone();
    owner.let_in(&key);
    let mut phone = on(&owner, &key);
    let both = steps(&phone, 1);
    phone.remove(&laptop);
    let without = steps(&phone, 1);
    put.here.by(&phone, both.clone());
    put.here.by(&phone, without.clone());
    put.here.by(&phone, ban(&put.mallory));
    let mut by_phone = put.there.clone();
    for change in put.says() {
        put.there.by(&put.owner, change);
    }
    assert_eq!(put.word(), Word::NotTheOwner(put.owner.id()));
    // Nor once the log lists it beside the other.
    put.there.by(&phone, both);
    assert_eq!(put.word(), Word::NotTheOwner(put.owner.id()));

    // The other one has its say, as soon as the log lists it.
    let said = put.says();
    assert!(by_phone.clone().try_by(&phone, said[0].clone()).is_err());
    by_phone.by(&phone, without);
    for change in said {
        by_phone.by(&phone, change);
    }
    put.there = by_phone;
    assert!(matches!(put.word(), Word::Counts(_)), "{:?}", put.word());
}
