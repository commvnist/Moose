//! A server on a machine that has none: `install`, and `restore` and `import`
//! there. All three go one way: an install with new settings, or with those of
//! the backup, whose messages are loaded into the new database before anything
//! of the server runs.
//!
//! [`State::installing`](crate::state::State) is written before anything is
//! made. While it is there, whatever there is of a server here is this install's
//! alone, so what was cut off is taken back whole ([`unmake`]), by the command
//! itself, by the run each minute, or by the next install. Without it whatever
//! is found is somebody's: then it stops, and says what it found.
//!
//! Nothing is open to anybody before a key for backups is confirmed, and the
//! last step is a change like any other ([`switch`]), from nothing to the first
//! set.

use crate::{
    backup,
    change::{self, Told},
    export,
    fault::{Done, Fault, Kind},
    key, log,
    machine::{Access, Ask, Errand, Form, Machine, Secret, beside, settings_in},
    output::{Exit, Stands, Talk, Trouble},
    release::{self, Release, Releases, Source},
    restore::{self, Given},
    run,
    sets::{self, Files, New},
    settings::{self, Settings},
    state::{self, SetNumber, State, Store, Wanted, What, locks::Lock},
    switch::{self, Plan},
    tick, uninstall, update,
    words::{self, Which},
};
use core::net::IpAddr;
use std::time::Duration;

/// The container that answers on the server's ports before it is there, to see
/// whether its name leads here.
const PROBE: &str = "moose-probe";
/// What that one and Caddy, the calls and the server take.
const PORTS: [&str; 5] = [
    "80:80",
    "443:443",
    "127.0.0.1:14443:443",
    "7881:80",
    "7882:7882/udp",
];
/// The first Docker that knows how to look at a part each second until it is up.
const DOCKER: u32 = 25;
const THERE: &str = "Nothing that is here was changed";

/// What `restore` and `import` say where a server is installed.
pub const ONLY_NEW: &str = "Settings can be given only where no server is installed yet. Here they are changed with: sudo moose set";

/// What somebody typed.
#[derive(Default)]
pub struct Asked<'a> {
    /// For a new server. One from a backup keeps its name without it.
    pub domain: Option<&'a str>,
    pub from: Option<From<'a>>,
    pub key_file: Option<&'a words::Source>,
    pub without_dns_check: bool,
    /// Settings that are to be so from the start.
    pub settings: &'a [(String, String)],
}

/// Where the messages of the new server come from.
pub enum From<'a> {
    Export(&'a words::Source),
    Backup(&'a Which),
}

/// Whether no server runs or ran here: then `restore` and `import` install one.
pub fn is_nothing(machine: &Machine) -> Done<bool> {
    match state::read(machine) {
        Ok(state) => Ok(state.good.is_none() || state.wanted == Wanted::Gone),
        Err(fault) if fault.is(Kind::Gone) => Ok(true),
        Err(fault) => Err(fault),
    }
}

pub fn command(machine: &Machine, typed: &[String], asked: &Asked) -> Exit {
    let talk = Talk::new(machine);
    let run = || -> Told {
        if let Some(domain) = asked.domain
            && !is_nothing(machine)?
        {
            return there_already(machine, &talk, domain);
        }
        let releases = Releases::new(machine, source(asked)?);
        install(machine, &talk, &releases, typed, asked)
    };
    change::exit(&talk, run())
}

fn source(asked: &Asked) -> Done<Source> {
    let named = asked
        .settings
        .iter()
        .map(|(name, value)| (name.clone(), Secret::new(value.clone())));
    Source::of(&named.collect())
}

/// The same command once more, for a server that runs: it shows the link to set
/// it up again, as long as nobody did.
fn there_already(machine: &Machine, talk: &Talk, domain: &str) -> Told {
    let state = state::read(machine)?;
    let settings = backup::settings_now(machine, &state)?;
    let here = settings::get(&settings, settings::DOMAIN);
    if here != domain {
        return Err(Trouble::as_before(format!(
            "The server {here} is installed on this machine already, and there is one to a machine"
        ))
        .to_do("To see how it is doing: sudo moose doctor"));
    }
    if state.wanted != Wanted::Running {
        return Err(
            Trouble::new(format!("{here} is installed here already"), Stands::Stopped).to_do(
                format!(
                    "To start it: sudo {} start",
                    machine.places.program().display()
                ),
            ),
        );
    }
    talk.say(&format!("{here} is installed here already."));
    show_link(machine, talk, here);
    Ok(())
}

// ---- The install ----

pub fn install(
    machine: &Machine,
    talk: &Talk,
    releases: &Releases,
    typed: &[String],
    asked: &Asked,
) -> Told {
    // The program of the release goes on where the one that was fetched ended.
    let (lock, release) = match releases.taken_over()? {
        Some((lock, release)) => (lock, Some(release)),
        None => begin(machine, talk, releases, typed, asked).map_err(nothing)?,
    };
    let mut store = clean(machine, &lock).map_err(|trouble| take_back(machine, &lock, trouble))?;
    let done = make(
        machine,
        talk,
        &lock,
        &mut store,
        releases,
        release.as_ref(),
        asked,
    );
    let (given, settings) = match done {
        Ok(done) => done,
        Err(trouble) => return Err(take_back(machine, &lock, trouble)),
    };
    let domain = settings::get(&settings, settings::DOMAIN);
    talk.say(&format!("\n{domain} is installed."));
    if given.is_some() {
        let _hold = machine.stop.hold();
        if let Err(fault) = restore::tidy(machine, &mut store) {
            log::note(machine, &fault.what);
        }
    }
    change::say_https(machine, talk, store.state());
    match &given {
        Some(given) => talk.say(&format!(
            "It goes on from {}. People's apps find it as soon as {domain} leads to this machine.",
            given.backup.manifest.made.words()
        )),
        None => show_link(machine, talk, domain),
    }
    talk.say("To look after it: sudo moose help");
    Ok(())
}

fn nothing(mut trouble: Trouble) -> Trouble {
    if trouble.server == Stands::AsBefore {
        trouble.server = Stands::Nothing;
    }
    trouble
}

/// What was made goes again. What can't go now, the run each minute takes away.
fn take_back(machine: &Machine, lock: &Lock, trouble: Trouble) -> Trouble {
    let _hold = machine.stop.hold();
    // Whether the last write got there is read again, not guessed.
    let gone = Store::open(machine, lock).and_then(|mut store| {
        if store.state().good.is_some() {
            return Ok(false);
        }
        unmake(machine, &mut store).map(|()| true)
    });
    let server = match gone {
        Ok(true) => Stands::Nothing,
        Err(fault) if fault.is(Kind::Gone) => Stands::Nothing,
        Ok(false) => Stands::HalfDone,
        Err(fault) => {
            log::note(machine, &fault.what);
            Stands::HalfDone
        }
    };
    Trouble { server, ..trouble }
}

/// Until the program of the release runs: looks around, and makes the folders
/// that it is put in. None: its owner built it.
fn begin(
    machine: &Machine,
    talk: &Talk,
    releases: &Releases,
    typed: &[String],
    asked: &Asked,
) -> Told<(Lock, Option<Release>)> {
    look_around(machine, asked)?;
    make_folders(machine)?;
    let lock = change::lock(machine, talk, "an install")?;
    if releases.is_built() {
        releases.put_own()?;
        return Ok((lock, None));
    }
    talk.say("Getting the newest version");
    let release = releases.newest(None, false)?;
    let lock = releases.hand_over(&release, typed, lock)?;
    Ok((lock, Some(release)))
}

fn make_folders(machine: &Machine) -> Done {
    let places = &machine.places;
    for (folder, access) in [
        (places.home.clone(), Access::OPEN),
        (places.host(), Access::SECRET),
        (places.bin(), Access::OPEN),
        (places.sets(), Access::SECRET),
        (places.backups(), Access::SECRET),
    ] {
        machine.ensure_folder(&folder, access)?;
    }
    Ok(())
}

/// Whether this machine can run a server, and has nothing of another.
fn look_around(machine: &Machine, asked: &Asked) -> Done {
    if !machine.units.are_there() {
        return Err(Fault::failed(
            "systemd doesn't run this machine, and Moose needs it to look after the server",
        ));
    }
    let about = machine.docker.about().map_err(|fault| match fault.kind {
        Kind::Stopped => fault,
        _ => fault.during(
            "Moose runs in Docker, and it doesn't answer. To install it: https://docs.docker.com/engine/install",
        ),
    })?;
    let major = about.version.split('.').next().and_then(|n| n.parse().ok());
    if major.is_none_or(|major: u32| major < DOCKER) {
        return Err(Fault::failed(format!(
            "Docker here is {}, and Moose needs {DOCKER} or newer",
            about.version
        )));
    }
    if about.compose.is_none() {
        return Err(Fault::failed(
            "Docker has no Compose here. Its package is called docker-compose-plugin",
        ));
    }
    match state::read(machine) {
        Err(fault) if fault.is(Kind::Gone) => only_ours(machine, asked)?,
        // What was cut off is this install's.
        Ok(state) if state.installing || state.wanted == Wanted::Gone => return Ok(()),
        Ok(state) if state.good.is_none() => only_ours(machine, asked)?,
        state => {
            state?;
            return Err(Fault::new(
                Kind::There,
                "A server is installed here already",
            ));
        }
    }
    no_data(machine)
}

/// The folder of the server has nothing in it but what an install makes before
/// it writes down that it is one.
fn only_ours(machine: &Machine, asked: &Asked) -> Done {
    let places = &machine.places;
    if machine.files.look(&places.home)?.is_none() {
        return Ok(());
    }
    let ours = ["host", "bin", "sets", "backups", "lost+found"];
    let names = machine.files.list(&places.home)?;
    if let Some(other) = names.iter().find(|name| !ours.contains(&name.as_str())) {
        return Err(Fault::new(
            Kind::There,
            format!(
                "This is an older installation. Remove it first: {} holds {other}. {THERE}",
                places.home.display()
            ),
        ));
    }
    let backups = match machine.files.look(&places.backups())? {
        Some(look) if look.form == Form::Folder => backup::names(machine)?,
        _ => Vec::new(),
    };
    if asked.from.is_none() && !backups.is_empty() {
        return Err(Fault::new(
            Kind::There,
            format!(
                "There are backups of a server in {}. To go on with it, type restore in place of install and the name. \
                 For a new server put that folder elsewhere first. {THERE}",
                places.backups().display()
            ),
        ));
    }
    Ok(())
}

/// Volumes with messages or members' files.
fn is_data(volume: &str) -> bool {
    sets::is_database_volume(volume) || volume == backup::VOLUME
}

fn no_data(machine: &Machine) -> Done {
    let docker = &machine.docker;
    let mut found = docker.volumes()?;
    // Also where somebody made them without Compose.
    for name in [settings::FIRST_VOLUME, backup::VOLUME] {
        if docker.volume(name)?.is_some() && !found.iter().any(|one| one == name) {
            found.push(name.into());
        }
    }
    found.retain(|name| is_data(name));
    if !found.is_empty() {
        return Err(Fault::new(
            Kind::There,
            format!(
                "Docker has data of another server here, in the volumes {0}. {THERE}. \
                 Only if nobody needs it: sudo docker volume rm {0}",
                found.join(" ")
            ),
        ));
    }
    if let Some(part) = docker.parts()?.first() {
        return Err(Fault::new(
            Kind::There,
            format!(
                "Docker has containers of another server here, {} among them. {THERE}",
                part.service
            ),
        ));
    }
    Ok(())
}

/// The state, which says from here on that an install is under way. What an
/// earlier one left is gone after this, and the run each minute is there to take
/// back what this one leaves.
fn clean<'m>(machine: &'m Machine, lock: &Lock) -> Told<Store<'m>> {
    let _hold = machine.stop.hold();
    let new = || State {
        installing: true,
        ..State::default()
    };
    let store = match Store::open(machine, lock) {
        Err(fault) if fault.is(Kind::Gone) => Store::make(machine, lock, new())?,
        store => {
            let mut store = store?;
            if store.state().wanted == Wanted::Gone {
                uninstall::delete(machine, &mut store)?;
                make_folders(machine)?;
            } else if store.state().change.is_some() {
                switch::settle(machine, &mut store)?;
            }
            if store.state().good.is_some() && store.state().wanted != Wanted::Gone {
                return Err(Trouble::new(
                    "The install before this one got through after all",
                    Stands::HalfDone,
                )
                .to_do("To see how it is doing: sudo moose doctor"));
            }
            unmake(machine, &mut store)?;
            store.write(|s| *s = new())?;
            store
        }
    };
    release::clear(machine, lock)?;
    tick::put_units(machine)?;
    put_command(machine)?;
    Ok(store)
}

/// Takes back an install that isn't done: its containers, its data, its
/// settings. Does nothing once one got well. What is kept is this program, the
/// key for backups that somebody saved, and Caddy's certificates, of which there
/// are only so many a week.
pub fn unmake(machine: &Machine, store: &mut Store) -> Done {
    if store.state().change.is_some() {
        store.write(|s| s.change = None)?;
    }
    if !store.state().installing {
        return Ok(());
    }
    let (docker, files, places) = (&machine.docker, &machine.files, &machine.places);
    docker.remove_named(PROBE)?;
    docker.down()?;
    for volume in docker.volumes()?.iter().filter(|name| is_data(name)) {
        docker.remove_volume(volume)?;
    }
    for file in [places.current(), places.env(), places.env_failed()] {
        files.remove(&beside(&file))?;
        files.remove(&file)?;
    }
    files.remove(&beside(&places.backup_key()))?;
    for folder in [
        places.import(),
        places.told(),
        places.asked(),
        places.page(),
        places.moved(),
        places.next(),
    ] {
        files.remove_all(&folder)?;
    }
    files.flush(&places.home)?;
    sets::clear(machine, store.state())?;
    uninstall::unhook(machine)?;
    store.write(|s| *s = State::default())
}

/// Puts the command in place that people type. Another program of that name
/// stays.
pub fn put_command(machine: &Machine) -> Done {
    let (command, program) = (machine.places.command(), machine.places.program());
    match machine.files.look(&command)? {
        Some(look) if look.form == Form::Link => {
            if machine.files.read_link(&command)? == program {
                return Ok(());
            }
        }
        None => {}
        Some(_) => {
            Talk::new(machine).wrong(&format!(
                "{} is another program, so type {} instead",
                command.display(),
                program.display()
            ));
            return Ok(());
        }
    }
    machine.put_link(&program, &command)
}

/// All of it, up to a server that is well. Gives the backup it went on from, and
/// its settings.
fn make<'m>(
    machine: &'m Machine,
    talk: &Talk,
    lock: &Lock,
    store: &mut Store<'m>,
    releases: &Releases,
    release: Option<&Release>,
    asked: &Asked,
) -> Told<(Option<Given>, Settings)> {
    let (to, given) = prepare(machine, talk, store, releases, release, asked)?;
    machine.stop.check()?;
    let now = machine.clock.now();
    store.write(|s| {
        s.wanted = Wanted::Running;
        s.nights.last = Some(now);
        if let Some(release) = release {
            release::taken(s, release);
        }
    })?;
    let plan = Plan {
        what: What::Install,
        to,
        databases: None,
        env: None,
        answered: false,
    };
    talk.say("Starting the server");
    change::told(switch::change(machine, lock, store, &plan))?;
    Ok((given, settings_in(&sets::env(machine, to)?)))
}

fn prepare(
    machine: &Machine,
    talk: &Talk,
    store: &mut Store,
    releases: &Releases,
    release: Option<&Release>,
    asked: &Asked,
) -> Done<(SetNumber, Option<Given>)> {
    // Before all else: it opens what a key opens.
    match release {
        Some(release) => releases.renew_age(release)?,
        None => releases.built_age()?,
    }
    let files = match release {
        Some(release) => Files::of_release(releases, release)?,
        None => Files::of_build(releases)?,
    };
    let given = asked.from.as_ref();
    let given = given.map(|from| open(machine, talk, store, from, asked.key_file));
    let given = given.transpose()?;
    let theirs = given.as_ref().map(|given| settings_in(&given.env));
    let domain = match (&theirs, asked.domain) {
        (Some(theirs), None) => settings::get(theirs, settings::DOMAIN).to_string(),
        (_, domain) => domain.unwrap_or_default().to_string(),
    };
    if theirs.is_some() && asked.domain.is_some() {
        talk.say(&format!(
            "The server goes on as {domain}. People's apps go there by themselves only if its owner signed this address in the app before the export"
        ));
    }

    let address = find_address(machine, talk, &files, &domain, theirs.as_ref(), asked)?;
    let env = match &given {
        Some(given) => moved(machine, &given.env, &address, asked)?,
        None => new_settings(machine, &domain, &address, asked)?,
    };
    let opener = match (&given, asked.key_file) {
        (Some(_), _) => None,
        (None, Some(file)) => Some(key::given(machine, file)?),
        (None, None) => match key::read(machine) {
            Ok(keeper) => {
                talk.say(&format!(
                    "Backups are for the key {}, which you saved before.",
                    keeper.words()
                ));
                None
            }
            Err(fault) if matches!(fault.kind, Kind::Gone | Kind::Damaged) => {
                Some(key::make(machine, talk)?)
            }
            Err(fault) => return Err(fault),
        },
    };
    let opener = opener
        .as_ref()
        .or(given.as_ref().map(|given| &given.opener));
    if let Some(opener) = opener {
        key::set(machine, opener)?;
    }
    let by_itself = match &given {
        Some(given) => given.facts.auto_update,
        None => ask_about_nights(machine, releases)?,
    };

    // Nobody is asked anything from here on.
    let (image, version, back_to) = match release {
        Some(release) => {
            let version = release.version();
            talk.say(&format!("Getting Moose {version}"));
            (releases.image(release)?, version, release.back_to())
        }
        None => {
            let (image, version) = sets::take_build(machine)?;
            (image, version, None)
        }
    };
    if let Some(given) = &given {
        let of = given.backup.manifest.version;
        if of > version {
            return Err(Fault::new(
                Kind::Refused,
                format!("The backup is of Moose {of}, and {version} can't read it"),
            ));
        }
    }
    machine.put(&machine.places.env(), env.as_bytes(), Access::SECRET)?;
    store.write(|s| {
        if let Some(given) = &given {
            *s = going_on(&given.facts, s);
        }
        s.auto_update = by_itself;
    })?;
    run::folders(machine)?;
    let new = New {
        files: &files,
        env: &env,
        env_before: &env,
        image: &image,
        version,
        back_to,
    };
    talk.say("Getting what it needs beside it: PostgreSQL, LiveKit and Caddy");
    let to = update::set_of(machine, talk, store.state(), &new, &settings_in(&env))?;
    if let Some(given) = &given {
        restore::into_new(machine, talk, given, to, asked.domain.is_some())?;
    }
    Ok((to, given))
}

/// What was true of the server where the backup was made, and is here too.
fn going_on(theirs: &State, here: &State) -> State {
    State {
        installing: here.installing,
        restoring: here.restoring.clone(),
        history: theirs.history.clone(),
        newest_ran: theirs.newest_ran,
        next_link: theirs.next_link.clone(),
        backup: state::Backups {
            number: theirs.backup.number,
            ..Default::default()
        },
        ..State::default()
    }
}

/// The backup, opened. It is of no matter yet what is in its database.
fn open(
    machine: &Machine,
    talk: &Talk,
    store: &mut Store,
    from: &From,
    key_file: Option<&words::Source>,
) -> Done<Given> {
    match from {
        From::Backup(which) => {
            let folder = restore::find(machine, which)?;
            let given = restore::open(machine, talk, &folder, key_file)?;
            store.write(|s| s.restoring = Some(given.backup.name.clone()))?;
            Ok(given)
        }
        From::Export(from) => {
            let opener = export::opener(machine, talk, from, key_file)?;
            store.write(|s| s.restoring = Some(String::new()))?;
            talk.say("Reading what was exported");
            export::unpack(machine, from, opener)
        }
    }
}

fn ask_about_nights(machine: &Machine, releases: &Releases) -> Done<Option<bool>> {
    if releases.is_built() || !machine.terminal.is_there() {
        return Ok(None);
    }
    let question = "Shall new versions install themselves at night, some days after they come out, and go back by themselves if one doesn't work? It backs up first. Type yes or no:";
    for _ in 0..3 {
        let Some(typed) = machine.terminal.ask(question)? else {
            break;
        };
        match typed.trim() {
            "yes" | "y" => return Ok(Some(true)),
            "no" | "n" => return Ok(Some(false)),
            _ => {}
        }
    }
    Ok(None)
}

/// The link with which somebody sets the server up and becomes its owner. It
/// lets in whoever has it, so it goes to the screen and nowhere else.
fn show_link(machine: &Machine, talk: &Talk, domain: &str) {
    let link = machine.parts_of(run::SERVER).and_then(|parts| {
        let server = parts
            .first()
            .ok_or_else(|| Fault::new(Kind::Away, "The server doesn't run"))?;
        machine
            .docker
            .exec(&server.id, &["moosed", "claim-link"], b"", 10_000)
    });
    match link {
        Ok(link) => {
            talk.say("\nOpen this link to set the server up and become its owner:\n");
            machine.terminal.show(&Secret::new(link.trim().to_string()));
            talk.say(&format!(
                "\nIt works once. For another one: sudo moose install {domain}\n\
                 Calls need TCP port 7881 and UDP port 7882 open to this machine, also in a\n\
                 firewall in front of it."
            ));
        }
        // It says so too once somebody did.
        Err(fault) => {
            log::note(machine, &fault.what);
            talk.say(&format!(
                "If nobody set it up yet, the link for that comes with: sudo moose install {domain}"
            ));
        }
    }
}

// ---- Its name and address ----

/// Whether nobody outside reaches it.
fn is_inside(address: &str) -> bool {
    match address.parse() {
        Ok(IpAddr::V4(address)) => {
            let [a, b, ..] = address.octets();
            address.is_private()
                || address.is_loopback()
                || address.is_link_local()
                || (a == 100 && (64..128).contains(&b))
        }
        Ok(IpAddr::V6(address)) => {
            address.is_loopback() || address.is_unique_local() || address.is_unicast_link_local()
        }
        Err(_) => true,
    }
}

/// Sees whether the name leads here, and gives the address that calls go to. A
/// server that moves may have its name lead elsewhere until it runs.
fn find_address(
    machine: &Machine,
    talk: &Talk,
    files: &Files,
    domain: &str,
    theirs: Option<&Settings>,
    asked: &Asked,
) -> Done<String> {
    let set = |name: &str| {
        let given = asked.settings.iter().find(|(given, _)| given == name);
        given.map(|(_, value)| value.as_str())
    };
    let tls = set(settings::TLS)
        .unwrap_or_else(|| theirs.map_or("", |theirs| settings::get(theirs, settings::TLS)));
    let (moves, tries_out) = (theirs.is_some(), tls == "internal");
    talk.say(&format!("Looking whether {domain} leads to this machine"));
    let found = machine.net.addresses(domain)?;
    // Most networks reach an old kind of address; not all reach a new one.
    let leads = found.iter().find(|one| one.contains('.')).or(found.first());
    if leads.is_none() && !moves && !asked.without_dns_check {
        return Err(Fault::new(
            Kind::Gone,
            format!(
                "{domain} leads nowhere yet. Point an A record for it at this machine (and an AAAA record, if it has IPv6), wait some minutes, and type the same again"
            ),
        ));
    }
    let own = machine.net.own_address()?;
    let usable = |address: &&String| tries_out || !is_inside(address);
    let given = set(settings::PUBLIC_IP).map(str::to_string);
    let address = given.or_else(|| {
        let (first, second) = if moves {
            (own.as_ref(), leads)
        } else {
            (leads, own.as_ref())
        };
        let first = first.filter(usable);
        // What the name leads to may be the other machine still.
        first.or(second.filter(usable).filter(|_| !moves)).cloned()
    });
    let address = address.ok_or_else(|| {
        Fault::failed(format!(
            "The address of this machine that people outside reach can't be seen from here, and calls need it. Type the same again with it at the end: {}=203.0.113.7",
            settings::PUBLIC_IP
        ))
    })?;
    let leads = leads.map(String::as_str);
    match reached(machine, files, domain, &address)? {
        (true, calls) => {
            talk.say(&format!("{domain} leads here"));
            if !calls {
                talk.wrong(&format!(
                    "Calls will go to {address}, and that didn't reach this machine on port 7881 from here. Some routers don't let a machine reach itself so. Else look at the firewall, for TCP 7881 and UDP 7882. If {domain} goes through a proxy, give this machine's own address: {}=203.0.113.7",
                    settings::PUBLIC_IP
                ));
            }
        }
        (false, _) if moves => talk.wrong(&format!(
            "{domain} doesn't lead here yet. Point its DNS record at {address}: until then HTTPS doesn't work here, and nobody finds the server"
        )),
        (false, _) if asked.without_dns_check => talk.wrong(&format!(
            "{domain} didn't reach this machine from here. It goes on, as you asked"
        )),
        (false, _) => {
            let why = not_reached(machine, domain, leads.unwrap_or("nowhere"), own.as_deref())?;
            return Err(Fault::failed(format!(
                "{why}. Then type the same again. If you are sure that it works from outside, add --skip-dns-check"
            )));
        }
    }
    Ok(address)
}

/// Answers on all ports of the server for a moment: so it is also known that
/// they are free. Whether the name, and the address for calls, led here.
fn reached(machine: &Machine, files: &Files, domain: &str, address: &str) -> Done<(bool, bool)> {
    let docker = &machine.docker;
    let image = files.image_of(run::WEB)?;
    sets::have_image(machine, &image, run::WEB)?;
    // No secret: the whole world may ask for it.
    let token = machine.new_secret(7)?;
    let errand = Errand {
        image: &image,
        args: &["caddy", "respond", "--listen", ":80", &token],
        network: Some("bridge"),
        ports: &PORTS,
        ..Errand::default()
    };
    docker.run_on(PROBE, &errand).map_err(|fault| match fault.kind {
        Kind::Failed => fault.during(
            "Moose needs the ports 80 and 443 for HTTPS, 7881 and UDP 7882 for calls, and 14443 on this machine alone. Something else may have one of them",
        ),
        _ => fault,
    })?;
    let answers = |url: &str| -> Done<bool> {
        let answer = machine.net.ask(&Ask {
            url,
            most: 1_000,
            limit: Duration::from_secs(5),
            at: None,
            any_certificate: false,
        });
        match answer {
            Ok(answer) => Ok(answer.body == token.as_bytes()),
            Err(fault) if fault.is(Kind::Stopped) => Err(fault),
            Err(_) => Ok(false),
        }
    };
    let look = || -> Done<(bool, bool)> {
        let name = format!("http://{domain}/");
        let mut led = answers(&name)?;
        for _ in 0..9 {
            if led {
                break;
            }
            machine.clock.sleep(Duration::from_secs(1))?;
            led = answers(&name)?;
        }
        let host = if address.contains(':') {
            format!("[{address}]")
        } else {
            address.to_string()
        };
        Ok((led, led && answers(&format!("http://{host}:7881/"))?))
    };
    let found = look();
    let _hold = machine.stop.hold();
    docker.remove_named(PROBE)?;
    found
}

/// What is likely wrong, and what to do about it.
fn not_reached(machine: &Machine, domain: &str, leads: &str, own: Option<&str>) -> Done<String> {
    let answer = machine.net.ask(&Ask {
        url: &format!("http://{domain}/"),
        most: 100_000,
        limit: Duration::from_secs(5),
        at: None,
        any_certificate: false,
    });
    let on = match answer {
        Ok(answer) => answer
            .header("location")
            .is_some_and(|to| (300..400).contains(&answer.code) && to.starts_with("https://")),
        Err(fault) if fault.is(Kind::Stopped) => return Err(fault),
        Err(_) => false,
    };
    let firewall = "ports 80 and 443 have to be open, and 7881 and UDP 7882 for calls";
    Ok(if on {
        format!(
            "{domain} ({leads}) sends people on to HTTPS before they get here, as a proxy does. Turn the proxy off for this name (\"DNS only\")"
        )
    } else if own == Some(leads) {
        format!(
            "{domain} is the address of this machine, {leads}, and nothing gets through to it on port 80. Look at its firewall: {firewall}"
        )
    } else if own.is_some_and(is_inside) {
        format!(
            "{domain} ({leads}) didn't get to this machine, which is {} behind a router. Have the router pass the ports on: {firewall}",
            own.unwrap_or_default()
        )
    } else {
        format!(
            "{domain} leads to {leads}, and this machine is {}. Point its DNS record here, and wait some minutes",
            own.unwrap_or("elsewhere")
        )
    })
}

// ---- Its settings ----

/// Half of what is free, in GB, for members' files.
fn media_gb(machine: &Machine) -> Done<u64> {
    let free = machine.files.room(&machine.docker.about()?.folder)?.free;
    Ok((free / 2_000_000_000).max(1))
}

/// A fifth of the machine's memory for each part: all of them together leave the
/// system some.
fn memory_mb(machine: &Machine) -> Done<u64> {
    let text = machine.read_text("/proc/meminfo".as_ref(), 100_000)?;
    let whole = text.as_ref().and_then(|text| {
        let line = text
            .lines()
            .find_map(|line| line.strip_prefix("MemTotal:"))?;
        line.trim().strip_suffix(" kB")?.parse::<u64>().ok()
    });
    Ok(whole.map_or(1_024, |kb| (kb / 1_024 / 5).max(512)))
}

fn new_settings(machine: &Machine, domain: &str, address: &str, asked: &Asked) -> Done<Secret> {
    let text = "# The settings of this Moose server. For what there is to set: sudo moose set\n\
                # What is changed here by hand counts from the next: sudo moose start\n\
                # Nobody but root may read this file.\n";
    let (media, memory) = (
        media_gb(machine)?.to_string(),
        memory_mb(machine)?.to_string(),
    );
    let (database, marks, calls, door) = (
        machine.new_secret(32)?,
        machine.new_secret(32)?,
        machine.new_secret(32)?,
        machine.new_secret(16)?,
    );
    let mut all = vec![
        (settings::DOMAIN, Some(domain)),
        (settings::PUBLIC_IP, Some(address)),
        (settings::CALLS_ON_443, Some("true")),
        (settings::MEDIA_MAX, Some(&media)),
        (settings::MEMORY, Some(&memory)),
        (settings::PASSWORD, Some(&database)),
        (settings::MARKS_KEY, Some(&marks)),
        (settings::CALLS_SECRET, Some(&calls)),
        (settings::DOOR, Some(&door)),
    ];
    given_over(&mut all, asked);
    Ok(settings::with(text, &all))
}

/// The settings of a backup, without what was of the machine it ran on.
fn moved(machine: &Machine, env: &str, address: &str, asked: &Asked) -> Done<Secret> {
    let memory = memory_mb(machine)?.to_string();
    let mut all = vec![
        (settings::PUBLIC_IP, Some(address)),
        (settings::MEMORY, Some(memory.as_str())),
        (release::SETTING, None),
        (settings::COMPOSE_FILE, None),
        (settings::DATABASE_VOLUME, None),
    ];
    if let Some(domain) = asked.domain {
        all.push((settings::DOMAIN, Some(domain)));
    }
    given_over(&mut all, asked);
    settings::with_marks_key(machine, &settings::with(env, &all))
}

/// What was typed counts more.
fn given_over<'a>(all: &mut Vec<(&'a str, Option<&'a str>)>, asked: &'a Asked) {
    for (name, value) in asked.settings {
        all.retain(|(one, _)| one != name);
        all.push((name, Some(value.as_str()).filter(|value| !value.is_empty())));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_that_nobody_outside_reaches_is_known() {
        for inside in [
            "127.0.0.1",
            "10.1.2.3",
            "192.168.1.4",
            "172.20.0.1",
            "169.254.1.1",
            "100.64.0.1",
            "::1",
            "fd00::1",
            "fe80::1",
            "no address",
        ] {
            assert!(is_inside(inside), "{inside}");
        }
        for outside in ["203.0.113.5", "172.32.0.1", "100.128.0.1", "2001:db8::1"] {
            assert!(!is_inside(outside), "{outside}");
        }
    }
}
