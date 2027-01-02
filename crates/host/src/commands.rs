//! From the words typed to what is done and the number the program ends with.

use crate::{
    accounts, backup, change, copies, doctor, export,
    install::{self, Asked},
    key, logs,
    machine::Machine,
    notice,
    output::{Exit, Talk},
    private, release, restore, rollback, tick, uninstall, update,
    words::{self, Command, Work},
};

/// Runs the command `typed` names, and says how it ended.
pub fn main(machine: &Machine, typed: &[String]) -> Exit {
    let talk = Talk::new(machine);
    let command = match words::parse(typed) {
        Ok(command) => command,
        Err(wrong) => {
            talk.wrong(&wrong);
            talk.wrong("To see what there is: sudo moose help");
            return Exit::WrongUse;
        }
    };
    match command {
        Command::Help => talk.say(words::HELP),
        Command::Version => talk.say(concat!("moose-host ", env!("CARGO_PKG_VERSION"))),
        Command::Backup => return backup::command(machine),
        Command::BackupKey(what) => return key::command(machine, &what),
        Command::BackupCopy(what) => return copies::command(machine, &what),
        Command::Work(Work::Backup) => return backup::work(machine),
        Command::Work(Work::Copies) => return copies::work(machine),
        Command::Work(Work::Update) => return update::work(machine, typed),
        Command::Update { newest } => return update::command(machine, typed, newest),
        Command::Set(what) => return change::set(machine, what.as_ref()),
        Command::Private(what) => return private::command(machine, &what),
        Command::Start { though_moved } => return change::start(machine, though_moved),
        Command::Stop => return change::stop(machine),
        Command::Install {
            domain,
            key_file,
            without_dns_check,
            settings,
        } => {
            let asked = Asked {
                domain: Some(&domain),
                from: None,
                key_file: key_file.as_ref(),
                without_dns_check,
                settings: &settings,
            };
            return install::command(machine, typed, &asked);
        }
        Command::Uninstall { delete_data } => return uninstall::command(machine, delete_data),
        Command::Restore {
            from,
            key_file,
            settings,
        } => return restore::command(machine, typed, &from, key_file.as_ref(), &settings),
        Command::Rollback { with_data } => return rollback::command(machine, with_data.as_ref()),
        Command::Export { to, here } => return export::command(machine, &to, here),
        Command::Import {
            from,
            key_file,
            new_address,
            settings,
        } => {
            let (key_file, new_address) = (key_file.as_ref(), new_address.as_deref());
            return export::import(machine, typed, &from, key_file, new_address, &settings);
        }
        Command::Tick => return tick::tick(machine),
        Command::AutoUpdate { on } => return release::auto_update(machine, on),
        Command::Releases { forget } => return release::command(machine, forget),
        Command::Doctor => return doctor::command(machine),
        Command::Logs { of, follow } => return logs::command(machine, of.as_deref(), follow),
        Command::Accounts(what) => return accounts::command(machine, &what),
        Command::Notice => return notice::command(machine),
    }
    Exit::Done
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::made_up::MadeUp;

    fn run(typed: &[&str]) -> (Exit, String) {
        let world = MadeUp::new();
        let typed: Vec<String> = typed.iter().map(|w| w.to_string()).collect();
        let exit = main(&world.machine(), &typed);
        (exit, world.with(|w| w.terminal.said.join("\n")))
    }

    #[test]
    fn says_its_version_and_refuses_what_it_does_not_know() {
        assert_eq!(
            run(&["version"]),
            (
                Exit::Done,
                format!("moose-host {}", env!("CARGO_PKG_VERSION"))
            )
        );
        let (exit, said) = run(&["bakcup"]);
        assert_eq!(exit, Exit::WrongUse);
        assert!(
            said.contains("bakcup") && said.contains("moose help"),
            "{said}"
        );
        assert_eq!(run(&["backup"]).0, Exit::NotDone);
    }
}
