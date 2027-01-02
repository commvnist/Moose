//! The server's containers: starting and stopping them, whether they are well,
//! and whether the server answers over HTTPS.

use crate::{
    fault::{Done, Fault, Kind},
    machine::{Access, Answer, Ask, Form, Health, Machine, Part, Project, Secret, Up},
    pipe::Bucket,
    sets,
    settings::{self, Settings},
    time::Moment,
};
use std::time::Duration;

pub const DATABASE: &str = "postgres";
pub const SERVER: &str = "moosed";
pub const CALLS: &str = "livekit";
pub const WEB: &str = "caddy";
pub const FRONT: &str = "front";
/// Answers in the place of a server that moved to another address, and says
/// where to.
pub const CLOSED: &str = "closed";

/// In the order in which they stop: the server first, so that one that is cut
/// off before that stopped nothing, and the database last.
const PARTS: [&str; 6] = [SERVER, CLOSED, WEB, FRONT, CALLS, DATABASE];

/// How long all of it may take to get well. A database that puts itself right
/// after lost power, or is brought up to a new version, takes its time.
const PATIENCE: Duration = Duration::from_secs(600);
/// The same for a part that has nothing to do as it starts.
const SOON: Duration = Duration::from_secs(60);
/// What the owner can ask for in the app.
pub const BUTTONS: [&str; 2] = ["backup", "update"];
/// The user the server runs as, in its image.
pub const SERVER_USER: u32 = 10_001;

/// The parts that have to run.
pub fn needed(settings: &Settings) -> Vec<&'static str> {
    let front = settings::shares(settings).then_some(FRONT);
    [DATABASE, CALLS, SERVER, WEB]
        .into_iter()
        .chain(front)
        .collect()
}

pub fn part<'p>(parts: &'p [Part], service: &str) -> Option<&'p Part> {
    parts.iter().find(|part| part.service == service)
}

/// Every part that has to run does, and is well.
pub fn is_well(parts: &[Part], settings: &Settings) -> bool {
    needed(settings)
        .iter()
        .all(|service| part(parts, service).is_some_and(Part::is_well))
}

/// Every part that has to run does, well or not.
pub fn all_run(parts: &[Part], settings: &Settings) -> bool {
    needed(settings)
        .iter()
        .all(|service| part(parts, service).is_some_and(|part| part.running))
}

/// Whether any part of the server runs.
pub fn any_runs(parts: &[Part]) -> bool {
    parts
        .iter()
        .any(|part| part.is_kept_up() && PARTS.contains(&part.service.as_str()))
}

/// What compose.yaml has the containers look into, which has to be there before.
pub fn folders(machine: &Machine) -> Done {
    let (files, places) = (&machine.files, &machine.places);
    for folder in [places.told(), places.asked(), places.page()] {
        machine.ensure_folder(&folder, Access::OPEN)?;
    }
    let page = places.page().join("index.html");
    if files.look(&page)?.is_none() {
        machine.put(&page, b"", Access::OPEN)?;
    }
    for name in BUTTONS {
        if files.look(&places.asked().join(name))?.is_none() {
            forget_button(machine, name)?;
        }
    }
    Ok(())
}

/// Whether the owner pressed a button in the app. All that counts is that the
/// server wrote its one byte: what the byte is, nobody reads.
pub fn is_asked(machine: &Machine, name: &str) -> Done<bool> {
    let look = machine.files.look(&machine.places.asked().join(name))?;
    Ok(look.is_some_and(|look| look.form == Form::File && look.bytes == 1))
}

/// Empties what holds more than the server ever writes there.
pub fn bound_asked(machine: &Machine) -> Done {
    for name in BUTTONS {
        let look = machine.files.look(&machine.places.asked().join(name))?;
        if look.is_some_and(|look| look.form != Form::File || look.bytes > 1) {
            forget_button(machine, name)?;
        }
    }
    Ok(())
}

/// Empties what the server writes a byte into when its owner presses a button.
pub fn forget_button(machine: &Machine, name: &str) -> Done {
    machine.put(
        &machine.places.asked().join(name),
        b"",
        Access::SECRET.owned_by(SERVER_USER, SERVER_USER),
    )
}

// ---- Starting ----

/// Makes and starts all of it. A Caddy that runs takes its new settings first,
/// and then holds people's requests for the moment the server is away.
fn make(machine: &Machine, project: &Project, settings: &Settings, wait: bool) -> Done {
    folders(machine)?;
    let docker = &machine.docker;
    no_longer_closed(machine)?;
    let parts = docker.parts()?;
    let shares = settings::shares(settings);
    // It has port 443, which Caddy takes back where it isn't shared any more.
    if let Some(front) = part(&parts, FRONT).filter(|_| !shares) {
        docker.remove(&[&front.id])?;
    }
    if part(&parts, WEB).is_some_and(|part| part.running) {
        for service in [WEB, FRONT].iter().take(if shares { 2 } else { 1 }) {
            let how = Up {
                services: &[service],
                wait: wait.then_some(SOON),
                alone: true,
                ..Up::default()
            };
            docker.up(project, &how)?;
        }
    }
    let how = Up {
        wait: wait.then_some(PATIENCE),
        tidy: true,
        ..Up::default()
    };
    docker.up(project, &how)
}

/// Starts all of it, what is ill too, and waits until it is well.
pub fn up(machine: &Machine, project: &Project, settings: &Settings) -> Done {
    mend(machine, &machine.docker.parts()?, |_| true)?;
    make(machine, project, settings, true)
}

/// The same without waiting.
pub fn up_and_go(machine: &Machine, project: &Project, settings: &Settings) -> Done {
    make(machine, project, settings, false)
}

/// All that nobody outside reaches.
pub fn up_inside(machine: &Machine, project: &Project) -> Done {
    folders(machine)?;
    no_longer_closed(machine)?;
    let how = Up {
        services: &[DATABASE, CALLS, SERVER],
        wait: Some(PATIENCE),
        ..Up::default()
    };
    machine.docker.up(project, &how)
}

/// The database alone.
pub fn up_database(machine: &Machine, project: &Project) -> Done {
    if machine.databases.answers()? {
        return Ok(());
    }
    let how = Up {
        services: &[DATABASE],
        wait: Some(PATIENCE),
        alone: true,
        ..Up::default()
    };
    machine.docker.up(project, &how)
}

/// It has the server's own name among the containers, so it goes before one runs.
fn no_longer_closed(machine: &Machine) -> Done {
    let parts = machine.docker.parts()?;
    part(&parts, CLOSED).map_or(Ok(()), |closed| machine.docker.remove(&[&closed.id]))
}

/// What a server that moved leaves here: all of it stands still but what says
/// where it went, if its owner said so, and the web server before that.
pub fn stand_closed(machine: &Machine, settings: &Settings) -> Done {
    let parts = machine.docker.parts()?;
    let says = says_where(machine)?;
    let front = settings::shares(settings).then_some(FRONT);
    let needed: Vec<&str> = [CLOSED, WEB].into_iter().chain(front).collect();
    let needed = if says { needed } else { Vec::new() };
    let is_up = |service: &&str| part(&parts, service).is_some_and(|part| part.running);
    let others = parts
        .iter()
        .filter(|part| !needed.contains(&part.service.as_str()))
        .any(|part| any_runs(std::slice::from_ref(part)));
    if others {
        stop(machine, true)?;
    } else if needed.iter().all(is_up) {
        return Ok(());
    }
    if needed.is_empty() {
        return Ok(());
    }
    let how = Up {
        services: &needed,
        alone: true,
        ..Up::default()
    };
    let project = sets::project(machine, &machine.places.current())?;
    machine.docker.up(&project, &how)
}

/// Whether the owner named another address before this server was closed.
pub fn says_where(machine: &Machine) -> Done<bool> {
    let look = machine.files.look(&machine.places.where_to())?;
    Ok(look.is_some_and(|look| look.form == Form::File && look.bytes > 0))
}

/// A part that hasn't answered for minutes, and runs for long enough.
pub fn is_stuck(part: &Part, now: Moment) -> bool {
    PARTS.contains(&part.service.as_str())
        && part.running
        && part.health == Some(Health::Ill)
        && part.failing >= 6
        && part.started.is_none_or(|at| now.since(at) >= 600)
}

/// Starts ill parts again that are `meant`: Docker does that with one that
/// ended, and not with one that runs and no longer answers. Those that need the
/// database are left until it is well: it may be all that is wrong with them.
/// Gives what it started again.
pub fn mend(
    machine: &Machine,
    parts: &[Part],
    meant: impl Fn(&Part) -> bool,
) -> Done<Vec<&'static str>> {
    let mut mended = Vec::new();
    let database = part(parts, DATABASE).is_none_or(Part::is_well);
    for service in [DATABASE, CALLS, SERVER, WEB, FRONT] {
        let ill = part(parts, service)
            .filter(|part| part.running && part.health == Some(Health::Ill) && meant(part));
        let Some(part) = ill else { continue };
        let waits = service == SERVER && !database;
        // One that answers is putting itself right, and needs the time.
        if waits || (service == DATABASE && machine.databases.answers()?) {
            continue;
        }
        machine.docker.restart(&part.id, Duration::from_secs(30))?;
        mended.push(service);
    }
    Ok(mended)
}

// ---- Stopping ----

/// Stops the server, and the database too or not. Once this is done Docker
/// itself said that none of it runs, and a start of the machine starts none.
/// What its owner runs beside it, by a file of their own, goes on.
pub fn stop(machine: &Machine, database_too: bool) -> Done {
    let running = || -> Done<Vec<(String, String)>> {
        let parts = machine.docker.parts()?;
        Ok(PARTS
            .iter()
            .filter(|service| database_too || **service != DATABASE)
            .flat_map(|service| parts.iter().filter(move |part| part.service == **service))
            .filter(|part| part.is_kept_up())
            .map(|part| (part.service.clone(), part.id.clone()))
            .collect())
    };
    for (_, id) in running()? {
        machine.docker.stop(&[&id], SOON)?;
    }
    match running()?.first() {
        Some((service, _)) => Err(Fault::failed(format!("Docker didn't stop {service}"))),
        None => Ok(()),
    }
}

// ---- What is wrong ----

/// The likeliest reason why it doesn't run: the last error of the first part
/// that isn't well. None if none says any.
pub fn why_not(machine: &Machine, settings: &Settings) -> Option<String> {
    let parts = machine.docker.parts().ok()?;
    for service in needed(settings) {
        let Some(part) = part(&parts, service).filter(|part| !part.is_well()) else {
            continue;
        };
        let mut said = Bucket::new(1 << 20);
        let logs = machine
            .docker
            .logs(&part.id, None, Some(60), false, &mut said);
        if logs.is_err() {
            continue;
        }
        let said = crate::output::clean(&String::from_utf8_lossy(&said.take()));
        let is_error = |line: &&str| {
            let line = line.to_lowercase();
            ["error", "fatal", "panic", "moosed: "]
                .iter()
                .any(|word| line.contains(word))
        };
        if let Some(line) = said.lines().rev().find(is_error) {
            let line = settings::hide(line.trim(), settings);
            let line: String = line.chars().take(300).collect();
            return Some(format!("{service}: {line}"));
        }
        if part.ended_with != 0 {
            return Some(format!(
                "{service} stops as it starts, with exit code {}, and gives no reason",
                part.ended_with
            ));
        }
    }
    None
}

// ---- HTTPS ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Https {
    Yes,
    /// On this machine, though its public address isn't reached from here, as
    /// behind some routers.
    Here,
    No,
}

/// Asked through the door of the Caddy that runs: in private mode there is no
/// other way in.
pub fn https(machine: &Machine, settings: &Settings) -> Done<Https> {
    let parts = machine.docker.parts()?;
    let Some(web) = part(&parts, WEB).filter(|part| part.running) else {
        return Ok(Https::No);
    };
    let door = machine.docker.setting(&web.id, settings::DOOR)?;
    let path = Secret::new(match &door {
        Some(door) => format!("{}/healthz", door.as_str()),
        None => "healthz".to_string(),
    });
    for (at, found) in [(None, Https::Yes), (Some("127.0.0.1"), Https::Here)] {
        match ask(machine, settings, &path, at) {
            Ok(answer) if (200..300).contains(&answer.code) => return Ok(found),
            Err(fault) if fault.is(Kind::Stopped) => return Err(fault),
            _ => {}
        }
    }
    Ok(Https::No)
}

/// A page of this server, as somebody outside gets it or, with `at`, from
/// another address than the one its name has.
pub fn ask(machine: &Machine, settings: &Settings, path: &str, at: Option<&str>) -> Done<Answer> {
    let url = Secret::new(format!(
        "https://{}/{path}",
        settings::get(settings, settings::DOMAIN)
    ));
    machine.net.ask(&Ask {
        url: &url,
        most: 100_000,
        limit: Duration::from_secs(5),
        at,
        any_certificate: settings::get(settings, settings::TLS) == "internal",
    })
}

/// Waits for it for so many seconds at most.
pub fn wait_https(machine: &Machine, settings: &Settings, patience: u64) -> Done<Https> {
    let began = machine.clock.uptime()?.seconds;
    loop {
        let found = https(machine, settings)?;
        let gone = machine.clock.uptime()?.seconds.saturating_sub(began);
        if found != Https::No || gone >= patience {
            return Ok(found);
        }
        machine.clock.sleep(Duration::from_secs(2))?;
    }
}

/// What to say of it to whoever started the server.
pub fn https_words(found: Https, settings: &Settings) -> String {
    let domain = settings::get(settings, settings::DOMAIN);
    match found {
        Https::Yes => format!("HTTPS works: https://{domain}"),
        Https::Here => format!(
            "HTTPS works on this machine, but https://{domain} couldn't be reached from here. Open it on a phone off your Wi-Fi."
        ),
        Https::No => format!("https://{domain} doesn't work yet. To see why: sudo moose doctor"),
    }
}
