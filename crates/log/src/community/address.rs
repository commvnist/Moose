//! Where the owner said the server is ([`pb::NewAddress`]), how an app tells
//! that a closed server speaks the truth, and that the one at the new address
//! is the same server.
//!
//! Nobody is sent elsewhere by who holds the old address or the server's key:
//! it takes an entry by the owner with their password or recovery key
//! ([`Community::moved_to`]). And nobody draws people to an address that the
//! owner named once by buying it: whoever answers there signs with the server's
//! key that they hold the newest entry the app knows ([`Addressed::shown_by`]).

use moose_crypto::chance::OsRng;
use moose_identity::address::Host;

use super::*;

/// Where the owner said that the server is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Addressed {
    pub address: String,
    /// The server's own key, which moves with it.
    pub server_key: PublicKey,
    /// The entry that says so.
    pub sequence: u64,
}

/// Why an app doesn't follow what a closed server says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NotMoved {
    #[error("the owner didn't say so, by what this device knows")]
    Unproven,
    #[error("the owner said something else since")]
    Older,
}

/// What `c` says; None where the server stays.
fn read(c: &pb::NewAddress) -> Result<Option<(String, PublicKey)>, EntryError> {
    let wrong = EntryError::Invalid("the new address isn't one of a server");
    if c.address.is_empty() {
        return match c.server_key.is_empty() {
            true => Ok(None),
            false => Err(wrong),
        };
    }
    // One spelling alone, so that whoever compares it needs no rules.
    if !Host::parse(&c.address).is_ok_and(|host| host.as_str() == c.address) {
        return Err(wrong);
    }
    Ok(Some((c.address.clone(), key(&c.server_key)?)))
}

/// The address that `entry` names, whoever signed it.
fn named(entry: &CommunityEntry) -> Option<Addressed> {
    let Some(PbChange::NewAddress(said)) = &entry.change else {
        return None;
    };
    let (address, server_key) = read(said).ok()??;
    Some(Addressed {
        address,
        server_key,
        sequence: entry.sequence,
    })
}

/// The address that a closed server gives, by nothing but its own word: for
/// somebody who knows nothing of it that could be compared.
pub fn says(moved: &pb::Moved) -> Option<String> {
    let entry = decode_entry(&moved.entry.as_ref()?.body)?;
    Some(named(&entry)?.address)
}

/// Whether `answer` to `asked` shows that the server which `moved` is of is
/// where that says. For what [`Community::moved_to`] found good alone.
pub fn is_there(moved: &pb::Moved, asked: &pb::HoldsAsked, answer: &Signed) -> bool {
    let entry = moved.entry.as_ref().and_then(|e| decode_entry(&e.body));
    let there = entry.and_then(|entry| named(&entry));
    there.is_some_and(|there| there.shown_by(asked, answer))
}

impl Community {
    pub(super) fn is_to_be_at(
        &mut self,
        cx: &Context,
        c: &pb::NewAddress,
    ) -> Result<Effect, EntryError> {
        if self.is_conversation() {
            return Err(EntryError::Invalid("only a community has an address"));
        }
        if !self.acts_as_owner(&cx.author) {
            return Err(EntryError::NotPermitted);
        }
        let said = read(c)?;
        if said.is_none() && self.new_address.is_none() {
            return Err(EntryError::Invalid("the server stays where it is already"));
        }
        // The same address may be said again: what an old password approved
        // convinces nobody who was away.
        self.new_address = said.map(|(address, server_key)| Addressed {
            address,
            server_key,
            sequence: cx.sequence,
        });
        self.address_changed = cx.sequence;
        Ok(Effect::None)
    }

    /// What this server, closed, answers from then on; `entries` are its whole
    /// log. None where the owner named no address.
    pub fn moved(&self, entries: &[Signed]) -> Option<pb::Moved> {
        let at = usize::try_from(self.new_address.as_ref()?.sequence).ok()?;
        let entry = entries.get(at)?.clone();
        let mut offer = None;
        let mut handed = Vec::new();
        let mut owners = BTreeSet::from([self.owner]);
        for signed in &entries[..at] {
            let Ok((said, author)) = open_entry(signed) else {
                continue;
            };
            let since = match said.change {
                Some(PbChange::SetCommunity(c)) if c.offer_to.is_some() => {
                    offer = Some((author, signed));
                    continue;
                }
                Some(PbChange::TakeOver(_)) => offer.take().map(|(from, offer)| {
                    owners.insert(from);
                    pb::OwnerSince {
                        offer: Some(offer.clone()),
                        taken: Some(signed.clone()),
                    }
                }),
                Some(PbChange::NewBeginning(c)) => c.owner_since.filter(|s| s.taken.is_some()),
                _ => None,
            };
            if since.is_some() {
                owners.insert(author);
            }
            handed.extend(since);
        }
        let accounts = owners.iter().filter_map(|who| self.account(who));
        Some(pb::Moved {
            entry: Some(entry),
            handed,
            accounts: accounts.map(|account| account.to_proto(0)).collect(),
        })
    }

    /// Where a closed server says that it is now, if its owner says so, by what
    /// this log knows. What this log holds of it counts. Of what came later
    /// the owner then must have signed it by a device and a password or recovery
    /// key that are theirs in the newest state shown.
    pub fn moved_to(&self, moved: &pb::Moved) -> Result<Addressed, NotMoved> {
        let signed = moved.entry.as_ref().ok_or(NotMoved::Unproven)?;
        let unproven = |_| NotMoved::Unproven;
        let (entry, author) = open_entry(signed).map_err(unproven)?;
        let way = key(&entry.approver).map_err(unproven)?;
        let device = key(&entry.device).map_err(unproven)?;
        let there = named(&entry).ok_or(NotMoved::Unproven)?;
        if entry.root_hash != self.root_hash {
            return Err(NotMoved::Unproven);
        }
        if entry.sequence <= self.address_changed {
            return match &self.new_address {
                Some(here) if *here == there => Ok(there),
                _ => Err(NotMoved::Older),
            };
        }
        // An entry this log would hold if it were the server's; or one dated to
        // before what it holds, when a lost device or an old recovery key
        // counted still.
        if entry.sequence <= self.head_sequence || entry.created_at < self.head_time {
            return Err(NotMoved::Unproven);
        }
        let mut known = self.clone();
        for account in &moved.accounts {
            let member = key(&account.account).ok();
            let Some(member) = member.and_then(|who| known.members.get_mut(&who)) else {
                continue;
            };
            let Behind::Account(held) = &mut member.account else {
                continue;
            };
            if let Ok(Offer::Newer(newer) | Offer::Replaces(newer)) = held.offer(&account.steps) {
                *held = Arc::new(newer);
            }
        }
        for since in &moved.handed {
            let taken = since.taken.as_ref().and_then(|t| open_entry(t).ok());
            let between = |t: &CommunityEntry| {
                t.sequence < entry.sequence
                    && (self.head_time..=entry.created_at).contains(&t.created_at)
            };
            let Some((taken, to)) = taken.filter(|(t, _)| between(t)) else {
                continue;
            };
            let made = known.made_by(&to, since, None, taken.created_at);
            if made == Some(beginning::Made::Owner) {
                known.owner_is(&to, taken.created_at);
                known.offer_changed = taken.sequence;
            }
        }
        let signs = known.account(&author).is_some_and(|account| {
            account.had_device(&device, entry.created_at)
                && account.which_way(&way, entry.created_at).is_some()
        });
        match signs && author == known.owner {
            true => Ok(there),
            false => Err(NotMoved::Unproven),
        }
    }

    /// What to ask at a new address, which `entry` names: whether the newest
    /// entry known here is held there, and that one where it is newer.
    pub fn asks_there(&self, entry: &Signed) -> Result<Vec<pb::HoldsAsked>, EntryError> {
        let (said, _) = open_entry(entry)?;
        let asks = |sequence: u64, hash: Hash| {
            let mut nonce = vec![0; 32];
            rand_core::RngCore::fill_bytes(&mut OsRng, &mut nonce);
            pb::HoldsAsked {
                nonce,
                root_hash: self.root_hash.to_vec(),
                sequence,
                hash: hash.to_vec(),
            }
        };
        let mut all = vec![asks(self.head_sequence, self.head_hash)];
        if said.sequence > self.head_sequence {
            all.push(asks(said.sequence, entry_hash(entry)));
        }
        Ok(all)
    }
}

/// The answer to `asked` by the server at `address` with the key `server`.
pub fn answer_held(
    server: &SigningKey,
    address: &str,
    asked: pb::HoldsAsked,
    held: bool,
) -> Signed {
    let holds = pb::Holds {
        asked: Some(asked),
        address: address.into(),
        held,
    };
    server.sign(Purpose::ServerHolds, holds.encode_to_vec())
}

impl Addressed {
    /// Whether `answer` to `asked` shows that the server is there.
    pub fn shown_by(&self, asked: &pb::HoldsAsked, answer: &Signed) -> bool {
        let signed = self.server_key.verify(Purpose::ServerHolds, answer).is_ok();
        let said = pb::Holds::decode(answer.body.as_slice());
        signed
            && said.is_ok_and(|said| {
                said.held && said.address == self.address && said.asked.as_ref() == Some(asked)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;

    const NEW: &str = "chat.new.example";

    fn server() -> SigningKey {
        SigningKey::from_seed(&[3; 32])
    }

    fn to(address: &str) -> PbChange {
        new_address(address, &server().public())
    }

    /// A community of an owner and two others, and what its owner then signed.
    fn town() -> (Log, Person, Person, Person) {
        let [owner, ann, bob] = [(); 3].map(|()| Person::new());
        let mut log = Log::found(&owner);
        log.admit(&owner, &ann);
        log.admit(&owner, &bob);
        (log, owner, ann, bob)
    }

    fn moved(log: &Log) -> pb::Moved {
        log.state.moved(&log.entries).unwrap()
    }

    #[test]
    fn new_address_needs_the_second_signature() {
        let (mut log, owner, ann, _) = town();
        let plain = log.try_with(&owner, None, to(NEW));
        assert_eq!(plain.unwrap_err(), EntryError::NeedsSecond);
        assert_eq!(log.state.new_address, None);
        assert_eq!(log.state.address_changed, 0);
        // Nobody else, not with their own, and not as the deputy.
        log.by(&owner, deputy(Some(ann.id())));
        let hers = log.try_by(&ann, to(NEW));
        assert_eq!(hers.unwrap_err(), EntryError::NotPermitted);

        log.try_with(&owner, Some(&owner.recovery.signing_key()), to(NEW))
            .unwrap();
        let said = log.state.new_address.clone().unwrap();
        assert_eq!(
            (said.address.as_str(), said.sequence),
            (NEW, log.state.head_sequence)
        );
        // So does taking it back, which changes where people go as well.
        let back = log.try_with(&owner, None, to(""));
        assert_eq!(back.unwrap_err(), EntryError::NeedsSecond);
        assert_eq!(log.state.new_address, Some(said));
        log.by(&owner, to(""));
        assert_eq!(log.state.new_address, None);
        assert!(log.try_by(&owner, to("")).is_err());

        for wrong in [
            "Chat.New.example",
            "https://x.example",
            "1.2.3.4",
            "x.example/y",
            " ",
        ] {
            assert!(log.try_by(&owner, to(wrong)).is_err(), "{wrong}");
        }
        let keyless = PbChange::NewAddress(pb::NewAddress {
            address: NEW.into(),
            server_key: Vec::new(),
        });
        assert!(log.try_by(&owner, keyless).is_err());
        Community::replay(&log.entries).unwrap();
    }

    #[test]
    fn a_closed_server_convinces_by_the_owners_word_alone() {
        let (mut log, owner, ann, _) = town();
        let away = log.state.clone();
        log.by(&owner, to(NEW));
        let there = log.state.new_address.clone().unwrap();
        assert_eq!(away.moved_to(&moved(&log)), Ok(there.clone()));
        assert_eq!(log.state.moved_to(&moved(&log)), Ok(there));

        // Somebody else's, one without the second signature, another community's.
        let signs = |who: &Person, way: Option<&SigningKey>, root: &Hash| {
            let way = way.map(|way| (way, root));
            let next = away.head_sequence + 1;
            let head = Some(away.head_hash);
            let entry = sign_approved(who.signer(), way, next, head, 9000, to(NEW), None);
            let accounts = vec![who.state.to_proto(0)];
            pb::Moved {
                entry: Some(entry),
                accounts,
                handed: Vec::new(),
            }
        };
        let root = &away.root_hash;
        let by_owner = signs(&owner, Some(&owner.password), root);
        assert!(away.moved_to(&by_owner).is_ok());
        for wrong in [
            signs(&ann, Some(&ann.password), root),
            signs(&owner, None, root),
            signs(&owner, Some(&ann.password), root),
            signs(&owner, Some(&owner.password), &[9; 32]),
            pb::Moved::default(),
        ] {
            assert_eq!(away.moved_to(&wrong), Err(NotMoved::Unproven));
        }
        // Nor one dated to before what the app knows.
        let dated = |at: u64| {
            let next = away.head_sequence + 1;
            let way = Some((&owner.password, root));
            let head = Some(away.head_hash);
            let entry = sign_approved(owner.signer(), way, next, head, at, to(NEW), None);
            pb::Moved {
                entry: Some(entry),
                ..by_owner.clone()
            }
        };
        assert!(away.moved_to(&dated(away.head_time)).is_ok());
        let back = dated(away.head_time - 1);
        assert_eq!(away.moved_to(&back), Err(NotMoved::Unproven));
        // A password that was replaced, by what the app knows, speaks no more.
        let mut renewed = owner.clone();
        renewed.renew(&[]);
        let mut knows = log_at(&away, &log);
        knows.by(&renewed, steps(&renewed, owner.state.steps().len()));
        assert_eq!(knows.state.moved_to(&by_owner), Err(NotMoved::Unproven));
    }

    /// The log as it was at `state`.
    fn log_at(state: &Community, log: &Log) -> Log {
        let held = usize::try_from(state.head_sequence).unwrap() + 1;
        Log {
            entries: log.entries[..held].to_vec(),
            state: state.clone(),
            time: log.time,
        }
    }

    #[test]
    fn old_server_put_back_wins_nobody() {
        let (mut log, owner, ..) = town();
        log.by(&owner, to("first.example"));
        let first = moved(&log);
        let before = log.state.clone();
        log.by(&owner, to(NEW));
        // A backup from when another address was named, and one from before the
        // owner took theirs back: who knows more stays with that.
        assert_eq!(log.state.moved_to(&first), Err(NotMoved::Older));
        assert!(log.state.moved_to(&moved(&log)).is_ok());
        assert!(before.moved_to(&moved(&log)).is_ok());
        log.by(&owner, to(""));
        assert_eq!(log.state.moved_to(&first), Err(NotMoved::Older));
        assert_eq!(log.state.moved(&log.entries), None);
    }

    #[test]
    fn who_was_away_while_the_owner_changed_follows_too() {
        let (mut log, owner, ann, bob) = town();
        let away = log.state.clone();
        let mut ann = ann;
        let had = ann.state.steps().len();
        ann.renew(&[]);
        log.by(&ann, steps(&ann, had));
        log.by(&owner, offer(ann.id()));
        log.by(&ann, take_over(&owner));
        log.by(&ann, offer(bob.id()));
        log.by(&bob, take_over(&ann));
        log.by(&bob, to(NEW));
        let says = moved(&log);
        assert!(away.moved_to(&says).is_ok());
        // Without what shows it, or with a link left out, nobody follows.
        let cut = pb::Moved {
            handed: says.handed[1..].to_vec(),
            ..says.clone()
        };
        assert_eq!(away.moved_to(&cut), Err(NotMoved::Unproven));
        let bare = pb::Moved {
            accounts: Vec::new(),
            ..says
        };
        assert_eq!(away.moved_to(&bare), Err(NotMoved::Unproven));
    }

    #[test]
    fn app_keeps_the_old_address_until_the_new_proves_itself() {
        let (mut log, owner, ..) = town();
        let away = log.state.clone();
        log.by(&owner, to(NEW));
        let entry = log.entries.last().unwrap();
        let there = log.state.new_address.clone().unwrap();
        // Who knows less than the entry asks for both.
        assert_eq!(log.state.asks_there(entry).unwrap().len(), 1);
        let asks = away.asks_there(entry).unwrap();
        assert_eq!(asks.len(), 2);
        assert_eq!(asks[1].hash, log.state.head_hash);

        let asked = &asks[0];
        let answers = |key: &SigningKey, address: &str, asked: &pb::HoldsAsked, held: bool| {
            answer_held(key, address, asked.clone(), held)
        };
        assert!(there.shown_by(asked, &answers(&server(), NEW, asked, true)));
        let other = SigningKey::generate();
        for (wrong, answer) in [
            ("another key", answers(&other, NEW, asked, true)),
            (
                "another name",
                answers(&server(), "old.example", asked, true),
            ),
            ("another question", answers(&server(), NEW, &asks[1], true)),
            ("not held", answers(&server(), NEW, asked, false)),
            ("no answer", Signed::default()),
        ] {
            assert!(!there.shown_by(asked, &answer), "{wrong}");
        }
    }
}
