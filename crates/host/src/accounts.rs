//! `accounts`: the accounts at home on this server. The server does it all; what
//! is here asks it, and a person before one is deleted.
//!
//! No name goes into the log or into an error, as owners show those to others.

use crate::{
    backup,
    fault::{Done, Fault, Kind},
    machine::Machine,
    output::{Exit, Talk, Trouble, clean},
    run,
    settings::{self, DOMAIN},
    state,
    words::Accounts,
};
use std::io::Write;

/// Of the list: a line for each of some fifty thousand accounts.
const MOST: usize = 8 << 20;
/// What `moosed accounts` says of one it doesn't know, and of one that owns a
/// community here.
const UNKNOWN: &str = "no account here is named";
const OWNS: &str = "owns a community on this server";

pub fn command(machine: &Machine, what: &Accounts) -> Exit {
    let talk = Talk::new(machine);
    match run(machine, &talk, what) {
        Ok(()) => Exit::Done,
        Err(trouble) => talk.trouble(&trouble),
    }
}

/// Runs a program of the server in its container, which has to be well.
pub fn in_server(machine: &Machine, args: &[&str]) -> Done<String> {
    let settings = backup::settings_now(machine, &state::read(machine)?)?;
    let parts = machine.docker.parts()?;
    let server = run::part(&parts, run::SERVER).filter(|part| part.is_well());
    let server = server.ok_or_else(|| {
        Fault::new(
            Kind::Away,
            "The server doesn't run or isn't ready yet, and only it can do that",
        )
    })?;
    machine
        .docker
        .exec(&server.id, args, b"", MOST)
        .map_err(|fault| Fault {
            what: settings::hide(&fault.what, &settings),
            ..fault
        })
}

/// The name alone, of what may be typed as the whole address.
fn plain(machine: &Machine, typed: &str) -> Done<String> {
    let wrong = |why: String| Err(Fault::new(Kind::Refused, why));
    let typed = typed.to_ascii_lowercase();
    let name = match typed.split_once('@') {
        None => typed,
        Some((name, at)) => {
            let settings = backup::settings_now(machine, &state::read(machine)?)?;
            let domain = settings::get(&settings, DOMAIN);
            if !at.eq_ignore_ascii_case(domain) {
                return wrong(format!(
                    "That account isn't at home here: this server is {domain}"
                ));
            }
            name.to_string()
        }
    };
    let fine = !name.is_empty()
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    if !fine {
        return wrong("An account's name has letters, digits and . _ - only".into());
    }
    Ok(name)
}

fn run(machine: &Machine, talk: &Talk, what: &Accounts) -> Result<(), Trouble> {
    let (verb, typed) = match what {
        Accounts::List => {
            let list = in_server(machine, &["moosed", "accounts"])?;
            let mut out = machine.terminal.output();
            out.write_all(clean(&list).as_bytes())
                .map_err(Fault::from)?;
            return Ok(out.finish()?);
        }
        Accounts::Suspend(name) => ("suspend", name),
        Accounts::Resume(name) => ("resume", name),
        Accounts::Delete { name, .. } => ("delete", name),
    };
    let name = plain(machine, typed)?;
    let mut args = vec!["moosed", "accounts", verb, &name];
    if let Accounts::Delete { owner, .. } = what {
        args.extend(owner.then_some("--owner"));
        sure(machine, &name)?;
    }
    in_server(machine, &args).map_err(why)?;
    talk.say(match what {
        Accounts::Suspend(_) => {
            "Done. That account is signed out of this server on every device within seconds, until: sudo moose accounts resume <name>"
        }
        Accounts::Resume(_) => "Done. That account can sign in again",
        _ => {
            "Done. The account is gone, and nobody can have its name again. What it wrote stays with those it wrote to, and backups hold the account for as long as they are kept"
        }
    });
    Ok(())
}

/// Nothing brings it back, so its name is typed once more.
fn sure(machine: &Machine, name: &str) -> Result<(), Trouble> {
    let typed = machine
        .terminal
        .ask("This deletes the account for good. To go on, type its name once more:")?;
    match typed {
        None => Err(Trouble::as_before(
            "An account is deleted only from a terminal, where its name is asked for once more",
        )),
        Some(typed) if typed.trim().eq_ignore_ascii_case(name) => Ok(()),
        Some(_) => Err(Trouble::as_before(
            "That isn't the same name, so nothing was deleted",
        )),
    }
}

fn why(fault: Fault) -> Trouble {
    if fault.what.contains(UNKNOWN) {
        return Trouble::as_before("There is no account of that name here")
            .to_do("To see them all: sudo moose accounts");
    }
    if fault.what.contains(OWNS) {
        return Trouble::as_before("That account owns a community on this server").to_do(
            "Have its owner hand the community over in the app first. To delete it all the same, add --owner: then nobody can manage that community any more",
        );
    }
    Trouble::from(fault)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        machine::made_up::MadeUp,
        places::Places,
        running_tests::{says_to, with_answer},
    };

    fn run(world: &MadeUp, what: Accounts) -> Exit {
        let exit = world.run(|machine| command(machine, &what)).ended();
        world.with(|w| {
            let log = w.disk.text(&Places::default().log()).unwrap_or_default();
            assert!(!log.contains("ann"), "{log}");
        });
        exit
    }
    fn delete() -> Accounts {
        Accounts::Delete {
            name: "Ann@chat.example.org".into(),
            owner: false,
        }
    }

    #[test]
    fn the_servers_own_words_are_known() {
        let words = include_str!("../../server/src/account/operator.rs");
        assert!(words.contains(UNKNOWN) && words.contains(OWNS));
    }

    #[test]
    fn an_account_is_deleted_only_by_whoever_types_its_name_twice() {
        let world = with_answer("ann", Ok(""));
        assert_eq!(run(&world, delete()), Exit::NotDone, "no terminal");
        for (types, exit) in [("bob", Exit::NotDone), ("ann", Exit::Done)] {
            world.with(|w| w.terminal.types.push_back(types.into()));
            assert_eq!(run(&world, delete()), exit, "{types}");
        }
        for wrong in ["ann@other.example", "--owner", "a;b", ""] {
            let what = Accounts::Suspend(wrong.into());
            assert_eq!(run(&world, what), Exit::NotDone, "{wrong}");
        }
        assert_eq!(run(&world, Accounts::Suspend("ann".into())), Exit::Done);
    }

    #[test]
    fn what_the_server_refuses_is_said_without_the_name() {
        for (said, heard) in [
            (format!("moosed: {UNKNOWN} ann"), "no account of that name"),
            (format!("moosed: ann {OWNS}; delete"), "add --owner"),
        ] {
            let world = with_answer("ann", Err(Fault::failed(said)));
            world.with(|w| w.terminal.types.push_back("ann".into()));
            assert_eq!(run(&world, delete()), Exit::NotDone);
            assert!(says_to(&world, heard));
        }
        let world = with_answer("accounts", Ok("name  made\nann  2027-01-01\n"));
        assert_eq!(run(&world, Accounts::List), Exit::Done);
        world.with(|w| assert!(w.terminal.out.ends_with(b"ann  2027-01-01\n")));
    }
}
