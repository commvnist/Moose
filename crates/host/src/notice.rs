//! `notice`: has the server send a test to the address that hears of trouble.

use crate::{
    accounts::in_server,
    backup,
    fault::Kind,
    machine::Machine,
    output::{Exit, Talk, Trouble},
    settings::{self, NOTICE_URL},
    state,
};

pub fn command(machine: &Machine) -> Exit {
    let talk = Talk::new(machine);
    let another = format!("To set another address: sudo moose set {NOTICE_URL}");
    let settings = state::read(machine).and_then(|state| backup::settings_now(machine, &state));
    let settings = match settings {
        Ok(settings) => settings,
        Err(fault) => return talk.trouble(&Trouble::from(fault)),
    };
    if settings::get(&settings, NOTICE_URL).is_empty() {
        return talk.trouble(
            &Trouble::as_before("No address is set that hears of trouble")
                .to_do(format!("To set one: sudo moose set {NOTICE_URL}")),
        );
    }
    match in_server(machine, &["moosed", "notice"]) {
        Ok(_) => {
            talk.say(&format!(
                "The test was sent. If it doesn't arrive within a minute, the address may be wrong. {another}"
            ));
            Exit::Done
        }
        Err(fault) if fault.is(Kind::Away) => talk.trouble(&Trouble::from(fault)),
        Err(fault) => talk.trouble(&Trouble::as_before(fault.what).to_do(another)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        fault::Fault,
        machine::made_up::MadeUp,
        running_tests::{says_to, set_by_hand, with_answer},
    };

    #[test]
    fn a_test_is_sent_and_what_went_wrong_names_no_address() {
        let world = with_answer("notice", Ok(""));
        assert_eq!(world.run(command).ended(), Exit::NotDone);
        assert!(says_to(&world, "moose set MOOSE_NOTICE_URL"));
        let url = "https://ntfy.example/SECRET-TOPIC";
        let set = |world: &MadeUp| {
            set_by_hand(world, NOTICE_URL, url);
            world.with(|w| w.secrets.insert("SECRET-TOPIC".into()));
        };
        set(&world);
        assert_eq!(world.run(command).ended(), Exit::Done);
        let fault = Fault::failed(format!("moosed: {url}: it answered 404"));
        let world = with_answer("notice", Err(fault));
        set(&world);
        assert_eq!(world.run(command).ended(), Exit::NotDone);
        assert!(says_to(&world, "it answered 404"));
        world.with(|w| assert!(w.leaks.is_empty(), "{:?}", w.leaks));
    }
}
