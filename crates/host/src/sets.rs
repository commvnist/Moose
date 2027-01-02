//! Sets: the files, settings and image that run together, each in a folder of
//! its own. Once a set is made nothing in it changes: every change makes a new
//! one, and going back is pointing `current` at the old one.
//!
//! ```text
//! sets/7/
//!   compose.yaml  Caddyfile  livekit.yaml
//!   .env          what its owner wrote, and what the program adds
//!   image         the image's name, which always means the same one
//!   version       0.19.0
//!   back-to       only where its release says so: the lowest version whose
//!                 server can use its database
//!   env.before    only where .env is another: what it was before this set
//! ```
//!
//! A release's image is `moose-release:<version>`, one that its owner built
//! `moose-build:<its id>`. Each set's image also has the name `moose-set:<n>`,
//! so that Docker keeps it as long as the set stays.

use crate::{
    backup,
    fault::{Done, Fault, Kind},
    machine::{Access, Machine, Project, Secret, settings_in},
    pipe::Sum,
    release::{self, Release, Releases, Source},
    settings::{self, Settings},
    state::{SetNumber, State, Version},
    time::Moment,
};
use std::path::Path;

/// What comes with the server, as the release or its owner's build has it.
pub struct Files {
    compose: Vec<u8>,
    caddyfile: Vec<u8>,
    livekit: Vec<u8>,
}

const COMPOSE: &str = "compose.yaml";
const CADDYFILE: &str = "Caddyfile";
const LIVEKIT: &str = "livekit.yaml";
const ENV: &str = ".env";
const IMAGE: &str = "image";
const VERSION: &str = "version";
const BEFORE: &str = "env.before";
const BACK_TO: &str = "back-to";

/// The volumes that compose.yaml makes, but for the one with the databases.
const VOLUMES: [&str; 3] = [backup::VOLUME, "moose_caddy_data", "moose_caddy_config"];

const SET_IMAGE: &str = "moose-set:";
const BUILD_IMAGE: &str = "moose-build:";
/// Of any file of a set.
const MOST: u64 = 1_000_000;

impl Files {
    fn from(mut file: impl FnMut(&str) -> Done<Vec<u8>>) -> Done<Files> {
        Ok(Files {
            compose: file(COMPOSE)?,
            caddyfile: file(CADDYFILE)?,
            livekit: file(LIVEKIT)?,
        })
    }
    pub fn of_set(machine: &Machine, set: SetNumber) -> Done<Files> {
        let folder = machine.places.set(set);
        Files::from(|name| machine.files.read(&folder.join(name), MOST))
    }
    pub fn of_release(releases: &Releases, release: &Release) -> Done<Files> {
        Files::from(|name| releases.bytes(release, name))
    }
    pub fn of_build(releases: &Releases) -> Done<Files> {
        Files::from(|name| releases.built(name))
    }
    /// The image that compose.yaml names for a service by itself.
    pub fn image_of(&self, service: &str) -> Done<String> {
        let text = String::from_utf8_lossy(&self.compose);
        let named = text
            .lines()
            .skip_while(|line| line.trim_end() != format!("  {service}:"))
            .skip(1)
            .take_while(|line| line.starts_with("    ") || line.trim().is_empty())
            .find_map(|line| line.trim().strip_prefix("image:"));
        named
            .map(|image| image.trim().to_string())
            .ok_or_else(|| Fault::damaged(format!("compose.yaml names no image for {service}")))
    }
    /// For [`settings::check`]: compose.yaml, and the owner's own beside it.
    pub fn read_by_compose(&self, machine: &Machine, settings: &Settings) -> Done<Vec<String>> {
        let mut texts = vec![String::from_utf8_lossy(&self.compose).into_owned()];
        for name in settings::own_files(settings) {
            let path = machine.places.home.join(&name);
            let text = machine.read_text(&path, MOST)?.ok_or_else(|| {
                Fault::failed(format!(
                    "COMPOSE_FILE in .env names {name}, and {} isn't there",
                    path.display()
                ))
            })?;
            texts.push(text.to_string());
        }
        Ok(texts)
    }
}

/// Whether compose.yaml gives a volume this name. Another project for Compose may
/// be called as the server's is, so its label alone doesn't say whose one is.
pub fn is_our_volume(name: &str) -> bool {
    VOLUMES.contains(&name) || is_database_volume(name)
}

/// The first one, or one that a restore made in the place of a damaged one.
pub fn is_database_volume(name: &str) -> bool {
    name.strip_prefix(settings::FIRST_VOLUME)
        .is_some_and(|rest| {
            rest.is_empty()
                || rest
                    .strip_prefix('_')
                    .is_some_and(|stamp| Moment::from_stamp(stamp).is_some())
        })
}

/// What a new set is made of.
pub struct New<'a> {
    pub files: &'a Files,
    /// The whole of what its owner has in `.env`, and what it was before.
    pub env: &'a str,
    pub env_before: &'a str,
    pub image: &'a str,
    pub version: Version,
    /// See [`back_to`].
    pub back_to: Option<Version>,
}

/// Makes a set. It is on the disk after this, and names no one else's number.
pub fn make(machine: &Machine, state: &State, new: &New) -> Done<SetNumber> {
    let files = &machine.files;
    let there = files.list(&machine.places.sets())?;
    let highest = there
        .iter()
        .filter_map(|name| name.parse().ok())
        .chain(named(state).map(|set| set.0))
        .fold(state.highest, u32::max);
    let set = SetNumber(highest + 1);
    let folder = machine.places.set(set);
    files.make_folder(&folder, Access::SECRET)?;
    let sum = |data: &[u8]| Sum::of(data).sha256;
    let env = settings::for_set(
        new.env,
        new.image,
        &sum(&new.files.caddyfile),
        &sum(&new.files.livekit),
    );
    let version = format!("{}\n", new.version);
    let image = format!("{}\n", new.image);
    for (name, data) in [
        (COMPOSE, &new.files.compose[..]),
        (ENV, env.as_bytes()),
        (IMAGE, image.as_bytes()),
        (VERSION, version.as_bytes()),
    ] {
        machine.write_new(&folder.join(name), data, Access::SECRET)?;
    }
    // Programs in containers read these two as users of their own.
    for (name, data) in [
        (CADDYFILE, &new.files.caddyfile),
        (LIVEKIT, &new.files.livekit),
    ] {
        machine.write_new(&folder.join(name), data, Access::OPEN)?;
    }
    if !settings::is_same(new.env, new.env_before) {
        let before = new.env_before.as_bytes();
        machine.write_new(&folder.join(BEFORE), before, Access::SECRET)?;
    }
    if let Some(back_to) = new.back_to {
        let text = format!("{back_to}\n");
        machine.write_new(&folder.join(BACK_TO), text.as_bytes(), Access::SECRET)?;
    }
    files.flush(&folder)?;
    files.flush(&machine.places.sets())?;
    machine
        .docker
        .name_image(new.image, &format!("{SET_IMAGE}{set}"))?;
    Ok(set)
}

fn line(machine: &Machine, set: SetNumber, name: &str) -> Done<String> {
    let path = machine.places.set(set).join(name);
    let text = machine.read_text(&path, MOST)?;
    let text = text.map(|text| text.trim().to_string());
    text.filter(|text| !text.is_empty())
        .ok_or_else(|| Fault::damaged(format!("{} isn't there, or is empty", path.display())))
}
pub fn version(machine: &Machine, set: SetNumber) -> Done<Version> {
    line(machine, set, VERSION)?.parse().map_err(Fault::damaged)
}
pub fn image(machine: &Machine, set: SetNumber) -> Done<String> {
    line(machine, set, IMAGE)
}
/// The lowest version that can go on with the database this set leaves. None:
/// its release names none.
pub fn back_to(machine: &Machine, set: SetNumber) -> Done<Option<Version>> {
    let path = machine.places.set(set).join(BACK_TO);
    match machine.files.look(&path)? {
        Some(_) => line(machine, set, BACK_TO)?
            .parse()
            .map(Some)
            .map_err(Fault::damaged),
        None => Ok(None),
    }
}
/// A set's whole `.env`.
pub fn env(machine: &Machine, set: SetNumber) -> Done<Secret> {
    let path = machine.places.set(set).join(ENV);
    let text = machine.read_text(&path, MOST)?;
    text.ok_or_else(|| Fault::damaged(format!("{} isn't there", path.display())))
}

/// The server as the files in `folder` have it: a set's, or `current`. Paths in
/// the files begin at the same place for every set.
pub fn project(machine: &Machine, folder: &Path) -> Done<Project> {
    let env = folder.join(ENV);
    let text = machine.read_text(&env, MOST)?;
    let text = text.ok_or_else(|| Fault::damaged(format!("{} isn't there", env.display())))?;
    let home = &machine.places.home;
    let own = settings::own_files(&settings_in(&text));
    Ok(Project {
        folder: home.clone(),
        env,
        files: [folder.join(COMPOSE)]
            .into_iter()
            .chain(own.iter().map(|name| home.join(name)))
            .collect(),
    })
}

// ---- Images ----

/// Gives the image that the owner built a name that stays with it, whatever they
/// build later. Gives that name, and the version it says it is.
pub fn take_build(machine: &Machine) -> Done<(String, Version)> {
    let built = machine.docker.image(release::BUILT_IMAGE)?.ok_or_else(|| {
        Fault::failed(format!(
            "There is no image {} on this machine: build it first",
            release::BUILT_IMAGE
        ))
    })?;
    let id = built.id.strip_prefix("sha256:").unwrap_or(&built.id);
    let name = format!("{BUILD_IMAGE}{}", id.chars().take(12).collect::<String>());
    machine.docker.name_image(&built.id, &name)?;
    let errand = crate::machine::Errand {
        image: &name,
        args: &["version"],
        ..Default::default()
    };
    let said = machine.docker.run(&errand, 1_000)?;
    let version = said.trim().strip_prefix("moosed ");
    let version = version.and_then(|version| version.parse().ok());
    Ok((
        name,
        version.ok_or_else(|| Fault::failed("Your image doesn't say which version it is"))?,
    ))
}

/// Has Docker hold each image a set needs. Somebody may have cleared Docker up:
/// the server's own comes from the release again, the others from where they are.
pub fn ensure_images(machine: &Machine, state: &State, set: SetNumber) -> Done {
    let docker = &machine.docker;
    drop_half_image(machine)?;
    let own = image(machine, set)?;
    if docker.image(&own)?.is_none() {
        let kept = format!("{SET_IMAGE}{set}");
        if docker.image(&kept)?.is_some() {
            docker.name_image(&kept, &own)?;
        } else if own.starts_with(BUILD_IMAGE) {
            return Err(Fault::new(
                Kind::Gone,
                "The image you built isn't in Docker any more, so the server can't start. Build it again, then: sudo moose update",
            ));
        } else {
            let source = Source::of(&settings_in(&env(machine, set)?))?;
            let releases = Releases::new(machine, source);
            let release = releases.to_go_back(state, version(machine, set)?)?;
            releases.image(&release)?;
            docker.name_image(&own, &kept)?;
        }
    }
    let project = project(machine, &machine.places.set(set))?;
    for planned in docker.plan(&project)? {
        have_image(machine, &planned.image, &planned.service)?;
    }
    Ok(())
}

/// Fetches the image of another maker if it isn't there. A power cut leaves half
/// of one that Docker takes for whole, so it is written down which that may be.
pub fn have_image(machine: &Machine, image: &str, service: &str) -> Done {
    drop_half_image(machine)?;
    if machine.docker.image(image)?.is_some() {
        return Ok(());
    }
    let note = machine.places.fetching();
    machine.put(&note, image.as_bytes(), Access::SECRET)?;
    let fetched = machine
        .docker
        .pull(image)
        .map_err(|fault| fault.during(&format!("Getting the image of {service}")))
        .and_then(|()| Releases::new(machine, Source::Ours).flush_images());
    // What Docker itself broke off it goes on from.
    let removed = machine.files.remove(&note);
    fetched.and(removed)
}

fn drop_half_image(machine: &Machine) -> Done {
    let note = machine.places.fetching();
    if let Some(image) = machine.read_text(&note, 1_000)? {
        machine.docker.remove_image(image.trim())?;
        machine.files.remove(&note)?;
    }
    Ok(())
}

// ---- Clearing ----

/// The sets that the state or the journal names.
fn named(state: &State) -> impl Iterator<Item = SetNumber> {
    let change = state.change.as_ref();
    [
        state.current,
        state.good,
        state.before,
        change.and_then(|change| change.from),
        change.map(|change| change.to),
    ]
    .into_iter()
    .flatten()
}

/// Removes every other set, and the images none of them needs. Whoever calls it
/// has the lock.
pub fn clear(machine: &Machine, state: &State) -> Done {
    let kept: Vec<SetNumber> = named(state).collect();
    let sets = machine.places.sets();
    let mut gone = false;
    for name in machine.files.list(&sets)? {
        if !kept.iter().any(|set| set.to_string() == name) {
            machine.files.remove_all(&sets.join(name))?;
            gone = true;
        }
    }
    if gone {
        machine.files.flush(&sets)?;
    }
    let mut names: Vec<String> = kept.iter().map(|set| format!("{SET_IMAGE}{set}")).collect();
    let mut versions = Vec::new();
    for set in &kept {
        names.push(image(machine, *set)?);
        versions.push(version(machine, *set)?);
    }
    let docker = &machine.docker;
    for name in docker.images()?.into_iter().flat_map(|image| image.names) {
        let ours = name.starts_with(SET_IMAGE) || name.starts_with(BUILD_IMAGE);
        if ours && !names.contains(&name) {
            match docker.remove_image(&name) {
                // A container still uses it: the next time, then.
                Err(fault) if fault.is(Kind::Failed) => {}
                removed => removed?,
            }
        }
    }
    Releases::new(machine, Source::Ours).drop_images(&versions)
}

// ---- The owner's own file ----

/// Puts what a change was tried with aside, as `.env.failed`, and what was there
/// before it back. Takes no room. What its owner wrote meanwhile stays.
pub fn env_back(machine: &Machine, tried: SetNumber) -> Done {
    let (files, places) = (&machine.files, &machine.places);
    let before = places.set(tried).join(BEFORE);
    if files.look(&before)?.is_none() {
        return Ok(());
    }
    if let Some(now) = settings::read(machine)? {
        if !settings::is_same(&now, &env(machine, tried)?) {
            return Ok(());
        }
        files.rename(&places.env(), &places.env_failed())?;
    }
    machine.put_in_place(&before, &places.env())
}
