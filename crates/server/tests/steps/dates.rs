//! A step bears the date of its making. What comes dated ahead would have a
//! recovery key count before its day, and what comes dated back would be
//! signed by one that doesn't count any more.

use super::*;

const HOUR: u64 = 60 * 60;
const DAY: u64 = 24 * HOUR;

fn named(laptop: &Person, at: u64) -> Signed {
    let mut laptop = laptop.clone();
    laptop.at = at;
    laptop.draft(&laptop.device, None, |draft| more(draft, &laptop))
}

impl Here {
    /// A step dated `at` at every door, with a renewal and a new account.
    async fn dated(&self, at: u64) -> Vec<(String, Done)> {
        let since = at.min(now()) - HOUR;
        let all = self
            .at_each_door(since, |laptop, _| named(laptop, at))
            .await;
        let mut all: Vec<_> = { all.into_iter() }
            .map(|(door, done)| (format!("{door:?}"), done))
            .collect();

        let mut person = entered_alone("pw").person("renews", since);
        account_for(&self.server.pool, &person).await;
        let before = self.held(&person).await;
        let token = session(&self.http, &person).await;
        person.at = at;
        let by = By::Password;
        let renewing = Renewing::begin(&self.http, &token, &person, by, "new", |draft| draft);
        let done = by_http(renewing.await.send(&self.http, &token).await);
        let changed = self.held(&person).await.head() != before.head();
        assert_eq!(changed, done.is_ok(), "{done:?}");
        all.push(("a renewal".into(), done));

        let name = format!("made{}", all.iter().filter(|(_, d)| d.is_ok()).count());
        let registering = Registering::begin(&self.http, &name, "pw", invited(CODE)).await;
        let registering = registering.unwrap_or_else(|e| panic!("{e:?}"));
        let person = registering.entered.person(&name, at);
        let done = by_http(registering.finish(&self.http, new_account(&person)).await);
        let held = chain_held(&self.server.pool, &person.id()).await;
        assert_eq!(held.is_some(), done.is_ok(), "{done:?}");
        all.push(("a new account".into(), done));
        all
    }
}

fn every(all: Vec<(String, Done)>, expected: Done) {
    for (door, done) in all {
        assert_eq!(done, expected, "{door}");
    }
}

#[tokio::test]
async fn steps_ahead_are_refused() {
    let here = Here::new().await;
    let all = here.dated(now() + HOUR).await;
    every(all, refused("ENTRY_REFUSED"));
    // Nor right after a restore.
    here.was_put_back(0).await;
    let all = here.dated(now() + HOUR).await;
    every(all, refused("ENTRY_REFUSED"));
}

#[tokio::test]
async fn steps_dated_back_are_refused() {
    let here = Here::new().await;
    let all = here.dated(now() - HOUR).await;
    every(all, refused("ENTRY_REFUSED"));
    // Clocks differ by minutes.
    let all = here.at_each_door(now() - HOUR, |laptop, _| named(laptop, now() - 240));
    each(all.await, Ok(()));
}

/// Devices come back for a month after one, and give back what it lost.
#[tokio::test]
async fn steps_dated_back_come_in_after_a_restore() {
    let here = Here::new().await;
    here.was_put_back(31).await;
    let all = here.dated(now() - HOUR).await;
    every(all, refused("ENTRY_REFUSED"));
    here.was_put_back(29).await;
    every(here.dated(now() - HOUR).await, Ok(()));
}

/// Somebody brought a new recovery key with the password, which counts after
/// a week, and the old one approved a step within that week.
struct Week {
    here: Here,
    /// As the server has them, whose week is over.
    ada: Person,
    /// What the old recovery key approved.
    step: Signed,
    bob: Person,
}

impl Week {
    async fn new() -> Self {
        let here = Here::new().await;
        let mut ada = Person::at(now() - 10 * DAY);
        ada.at = now() - 9 * DAY;
        let (way, old) = (same_key(&ada.password), ada.recovery.signing_key());
        let new = RecoveryKey::generate();
        ada.renew_by(&way, |draft| draft.recovery(&new.signing_key()));
        here.joins(&ada).await;
        ada.at = now() - 5 * DAY;
        let step = ada.draft(&ada.device, Some(&old), |draft| more(draft, &ada));
        here.was_put_back(1).await;
        let bob = here.member().await;
        Self {
            here,
            ada,
            step,
            bob,
        }
    }

    fn account(&self) -> pb::Account {
        followed_by(&self.ada, std::slice::from_ref(&self.step))
    }

    async fn is_taken(&self) -> bool {
        self.here.held(&self.ada).await.number() == self.ada.state.number() + 1
    }
}

/// Else whoever finds an old recovery key would sign as of a day on which it
/// counted.
#[tokio::test]
async fn a_step_by_a_recovery_key_that_counts_no_more_comes_back_only_by_somebody_else() {
    let week = Week::new().await;
    let (here, ada) = (&week.here, &week.ada);
    for door in [Door::Steps, Door::SignIn, Door::Entry] {
        let done = here.brought(door, &week.bob, ada, &week.step).await;
        assert_eq!(done, refused("ENTRY_REFUSED"), "{door:?}");
    }
    let mut client = here.client(ada).await;
    let own = client.give_steps(week.account()).await;
    assert_eq!(by_gateway(own), refused("ENTRY_REFUSED"));
    // Their own vouch isn't somebody else's, nor is a stranger's word.
    let change = || Change::Account(week.account());
    assert!(here.relays(ada, ada, change()).await.is_err());
    let stranger = Person::new();
    let mut client = here.client(&stranger).await;
    let by_stranger = client.give_steps(week.account()).await;
    assert_eq!(by_gateway(by_stranger), refused("ENTRY_REFUSED"));
    assert!(!week.is_taken().await);

    let mut client = here.client(&week.bob).await;
    let given = client.give_steps(week.account()).await;
    assert_eq!(by_gateway(given), Ok(()));
    assert!(week.is_taken().await);

    let week = Week::new().await;
    let change = Change::Account(week.account());
    let given = week.here.relays(&week.bob, &week.ada, change).await;
    assert_eq!(given, Ok(()));
    assert!(week.is_taken().await);
}

/// A new recovery key that the password brought waits for a week. Dated back,
/// it would count at once, and the person's own no more: so the account's
/// devices alone don't bring it, nor does anybody where the restore can't have
/// lost it.
#[tokio::test]
async fn a_recovery_key_that_the_password_brought_comes_back_only_by_somebody_else() {
    let here = Here::new().await;
    let mut ada = Person::at(now() - 20 * DAY);
    here.joins(&ada).await;
    let bob = here.member().await;
    let before = ada.clone();
    ada.at = now() - 8 * DAY;
    let (way, new) = (same_key(&ada.password), RecoveryKey::generate());
    let step = ada.renew_by(&way, |draft| draft.recovery(&new.signing_key()));
    here.was_put_back_to(1, Some(now() - 2 * DAY)).await;
    for door in [Door::Give, Door::SignIn, Door::Entry] {
        let done = here.brought(door, &bob, &before, &step).await;
        assert_eq!(done, refused("ENTRY_REFUSED"), "{door:?}");
    }
    here.was_put_back_to(1, Some(now() - 9 * DAY)).await;
    for door in [Door::SignIn, Door::Entry] {
        let done = here.brought(door, &bob, &before, &step).await;
        assert_eq!(done, refused("ENTRY_REFUSED"), "{door:?}");
    }
    assert_eq!(here.held(&ada).await.head(), before.state.head());
    let given = here.brought(Door::Give, &bob, &before, &step).await;
    assert_eq!(given, Ok(()));
    assert_eq!(here.held(&ada).await.head(), ada.state.head());
}
