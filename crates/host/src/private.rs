//! `private`: whether strangers see the server at all, and the link that lets
//! people in.
//!
//! A server has one link, or two while people change over. Its apps learn the
//! one it gives out, so that one must never stop working because a change went
//! back. So a new link is let in first, beside the one before, and given out
//! only in a second change ([`State::next_link`](crate::state::State)).

use crate::{
    change::{self, Told},
    fault::{Done, Fault, Kind},
    log,
    machine::{Machine, Secret, settings_in},
    output::{Exit, Talk, Trouble},
    pipe::Sum,
    run,
    settings::{self, DOOR, DOOR_BEFORE, PRIVATE, Settings},
    state::{self, Store, locks::Lock},
    words::Private,
};

pub fn command(machine: &Machine, what: &Private) -> Exit {
    let talk = Talk::new(machine);
    let told = match what {
        Private::Show | Private::Link => show(machine, &talk, *what == Private::Link),
        what => change(machine, &talk, what),
    };
    change::exit(&talk, told)
}

fn show(machine: &Machine, talk: &Talk, link: bool) -> Told {
    let state = state::read(machine)?;
    let settings = crate::backup::settings_now(machine, &state)?;
    let domain = settings::get(&settings, settings::DOMAIN);
    let hidden = settings::is_private(&settings);
    if link {
        if !hidden {
            talk.say(&format!(
                "{domain} isn't private, so people don't need this link: https://{domain} will do."
            ));
        }
        machine.terminal.show(&settings::link(&settings));
        return Ok(());
    }
    if hidden {
        talk.say(&format!(
            "{domain} is private: without its link, people get an empty page.\n\
             The link: sudo moose private link. Another one: sudo moose private new-link\n\
             To let anyone see the server: sudo moose private off"
        ));
    } else {
        talk.say(&format!(
            "{domain} isn't private: anyone who opens it sees that it is a Moose server.\n\
             To hide it from people without its link: sudo moose private on"
        ));
    }
    if !settings::get(&settings, DOOR_BEFORE).is_empty() {
        talk.say("Another link works too. To end it: sudo moose private forget-old");
    }
    Ok(())
}

/// One change of private mode under way.
struct At<'a, 'm> {
    machine: &'m Machine,
    talk: &'a Talk<'m>,
    lock: &'a Lock,
    store: Store<'m>,
    settings: Settings,
    env: Secret,
}

impl At<'_, '_> {
    fn get(&self, name: &str) -> &str {
        settings::get(&self.settings, name)
    }

    /// Has the server run with other settings. None takes one out.
    fn put(&mut self, changes: &[(&str, Option<&str>)]) -> Told {
        let is = settings::with(&self.env, changes);
        let both = (self.env.clone(), is.clone());
        change::change_settings(
            self.machine,
            self.talk,
            self.lock,
            &mut self.store,
            both,
            true,
        )?;
        (self.settings, self.env) = (settings_in(&is), is);
        Ok(())
    }

    fn is_next(&self, door: &str) -> bool {
        self.store.state().next_link.as_deref() == Some(&Sum::of(door.as_bytes()).sha256)
    }

    fn show_link(&self) {
        self.machine.terminal.show(&settings::link(&self.settings));
    }

    /// Asks the server who wouldn't get in by the one link there will be.
    fn who_is_out(&self) -> Done<Vec<(String, u64)>> {
        let parts = self.machine.docker.parts()?;
        let server = run::part(&parts, run::SERVER).filter(|part| part.is_well());
        let server = server.ok_or_else(|| {
            Fault::failed("The server isn't well, so it can't say who would be shut out. To see why: sudo moose doctor")
        })?;
        let said = self
            .machine
            .docker
            .exec(&server.id, &["moosed", "private-check"], b"", 100_000)
            .map_err(|fault| fault.during("The server couldn't say who would be shut out"))?;
        let counted = |line: &str| {
            let (what, number) = line.split_once(": ")?;
            Some((what.to_string(), number.parse().ok()?))
        };
        Ok(said.lines().filter_map(counted).collect())
    }

    fn say_out(&self, out: &[(String, u64)], words: &[(&str, &str)]) {
        for (what, text) in words {
            if let Some((_, number)) = out.iter().find(|(name, n)| name == what && *n > 0) {
                self.talk.say(&format!("  {text}: {number}"));
            }
        }
    }

    /// A server nobody set up yet has a link for that, which a change of its
    /// address changes too.
    fn show_set_up(&self) {
        let link = self.machine.parts_of(run::SERVER).and_then(|parts| {
            let server = parts.first().ok_or_else(|| Fault::failed("It is gone"))?;
            self.machine
                .docker
                .exec(&server.id, &["moosed", "claim-link"], b"", 10_000)
        });
        if let Ok(link) = link {
            self.talk
                .say("It isn't set up yet, and the link for that is another one now:");
            self.machine
                .terminal
                .show(&Secret::new(link.trim().to_string()));
        }
    }

    /// A restore of the newest backup is to bring back the links there are now.
    fn back_up(&self) {
        match self.machine.units.start(&change::unit("backup")) {
            Ok(()) => self
                .talk
                .say("A backup is being made, so that a restore keeps to this"),
            Err(fault) => {
                log::note(self.machine, &fault.what);
                self.talk.wrong(
                    "The newest backup doesn't have this change, so a restore of it would undo it. To make one: sudo moose backup",
                );
            }
        }
    }
}

fn change(machine: &Machine, talk: &Talk, what: &Private) -> Told {
    let lock = change::lock(machine, talk, "a change of private mode")?;
    let store = change::known(machine, talk, &lock)?;
    let (settings, env) = change::ready(machine, store.state())?;
    let mut at = At {
        machine,
        talk,
        lock: &lock,
        store,
        settings,
        env,
    };
    match what {
        Private::On => on(&mut at),
        Private::Off => off(&mut at),
        Private::NewLink => new_link(&mut at),
        _ => forget_old(&mut at),
    }
}

fn on(at: &mut At) -> Told {
    let domain = at.get(settings::DOMAIN).to_string();
    if settings::is_private(&at.settings) {
        at.talk.say(&format!("{domain} is private already"));
        return Ok(());
    }
    let out = at.who_is_out()?;
    at.talk.say(
        "Private mode hides this server from anyone without its link: they get an empty page.",
    );
    at.say_out(
        &out,
        &[
            (
                "devices",
                "Signed-in devices that won't get in until the link is opened there",
            ),
            ("invites", "Invite links made before now that stop working"),
        ],
    );
    if settings::shares(&at.settings) {
        at.talk.say(&format!(
            "One packet to port 443 or 7881 still shows that calls are served here. Against that: sudo moose set {}=no, and close port 7881.",
            settings::CALLS_ON_443
        ));
    }
    at.talk.say("To undo it: sudo moose private off");
    change::agree(at.machine, "Turn it on?")?;
    at.put(&[(PRIVATE, Some("true"))])?;
    at.back_up();
    // It is on, whatever this finds.
    match stranger_sees(at.machine, &at.settings) {
        Ok(false) => at.talk.say(&format!("{domain} is private")),
        Ok(true) => at.talk.wrong(&format!(
            "Private mode is on, but a stranger who opens https://{domain} still sees something. Another program may answer there, such as a proxy of yours: only this server's own Caddy hides it. To see more: sudo moose doctor"
        )),
        Err(fault) => at.talk.wrong(&format!(
            "Private mode is on. What a stranger sees couldn't be looked at: {}",
            fault.what
        )),
    }
    at.talk.say("To let in a device, or a person who already has an account, give them this link. Anyone who has it can see that this server exists:");
    at.show_link();
    at.show_set_up();
    Ok(())
}

/// Whether one without the link gets anything but the empty page.
fn stranger_sees(machine: &Machine, settings: &Settings) -> Done<bool> {
    // Where the name leads back here only from outside, it is asked here.
    let here = run::https(machine, settings)? == run::Https::Here;
    for (path, code) in [
        ("", 200),
        ("healthz", 404),
        (".well-known/moose/server", 404),
        ("livekit/", 404),
        ("index.html", 200),
    ] {
        match run::ask(machine, settings, path, here.then_some("127.0.0.1")) {
            Ok(answer) if answer.code != code || !answer.body.is_empty() => return Ok(true),
            Err(fault) if fault.is(Kind::Stopped) => return Err(fault),
            // No answer shows nothing.
            _ => {}
        }
    }
    Ok(false)
}

fn off(at: &mut At) -> Told {
    let domain = at.get(settings::DOMAIN).to_string();
    if !settings::is_private(&at.settings) {
        at.talk.say(&format!("{domain} isn't private"));
        return Ok(());
    }
    at.put(&[(PRIVATE, Some("false"))])?;
    at.talk.say(&format!(
        "Anyone can see {domain} again. People's apps and links go on working"
    ));
    at.back_up();
    Ok(())
}

fn new_link(at: &mut At) -> Told {
    let before = Secret::new(at.get(DOOR_BEFORE).to_string());
    let new = if before.is_empty() {
        let new = at.machine.new_secret(16)?;
        let sum = Sum::of(new.as_bytes()).sha256;
        at.store.write(|s| s.next_link = Some(sum))?;
        at.put(&[(DOOR_BEFORE, Some(&new))])?;
        new
    } else if at.is_next(&before) {
        // It was broken off between the two changes, and goes on with this one.
        before
    } else {
        return Err(Trouble::as_before(
            "The link before this one still works, and there can't be three",
        )
        .to_do("To end it first: sudo moose private forget-old"));
    };
    let old = Secret::new(at.get(DOOR).to_string());
    at.put(&[(DOOR, Some(&new)), (DOOR_BEFORE, Some(&old))])
        .map_err(|trouble| match trouble.to_do {
            Some(_) => trouble,
            None => trouble.to_do("Nobody is shut out. To try again: sudo moose private new-link"),
        })?;
    at.talk.say("The new link works now:");
    at.show_link();
    at.talk.say(
        "The old one works too, until you end it. Once your people have opened the app: sudo moose private forget-old\n\
         Bots and open invites that have the old link in their address stop with it. So first give bots the new address, and make new invites.",
    );
    if let Ok(out) = at.who_is_out() {
        at.say_out(
            &out,
            &[("banned", "Banned accounts that won't get the new link, and can use the old one until it ends")],
        );
    }
    at.back_up();
    Ok(())
}

fn forget_old(at: &mut At) -> Told {
    if at.get(DOOR_BEFORE).is_empty() {
        at.talk
            .say("Only one link works, so there is no old one to end");
        return Ok(());
    }
    let out = at.who_is_out()?;
    at.talk
        .say("The link that stays is the one that sudo moose private link shows.");
    at.say_out(
        &out,
        &[
            (
                "devices",
                "Signed-in devices yet to use that link, which has to be opened there",
            ),
            ("banned", "Banned accounts that won't get that link"),
        ],
    );
    at.talk.say(
        "Bots and open invites that have the other link in their address stop with it. So first give bots the right address, and make new invites.",
    );
    change::agree(at.machine, "End the other link?")?;
    at.put(&[(DOOR_BEFORE, None)])?;
    at.talk
        .say("Only one link works now. To see it: sudo moose private link");
    at.show_set_up();
    at.back_up();
    Ok(())
}
