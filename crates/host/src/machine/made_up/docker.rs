//! Docker and PostgreSQL as far as the program can tell. It reads compose.yaml
//! as it is, by its indents: a service is a name two spaces in, and what is
//! below it, with the settings filled in, is what its hash is of.

use super::{MadeUp, World, secret_free};
use crate::{
    fault::{Done, Fault, Kind},
    machine::{
        About, Database, Databases, Docker, Errand, Health, Image, Part, Planned, Project, Secret,
        Up, settings_in,
    },
    pipe::{Out, Sink, Sum},
    time::Moment,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

/// Whether a container gets well.
pub type Healthy = Arc<dyn Fn(&Container) -> bool + Send + Sync>;
/// What a container does to the databases as it starts, such as bringing them
/// up to its own version.
pub type Starts = Arc<dyn Fn(&Container, &mut BTreeMap<String, Vec<u8>>) + Send + Sync>;
/// What a program in a container answers; None lets the next one try.
pub type Answers = Arc<dyn Fn(&[&str], &[u8]) -> Option<Done<String>> + Send + Sync>;
/// The same for one that reads or changes the databases. Asked first.
pub type Works = Arc<
    dyn Fn(&[&str], &[u8], &mut BTreeMap<String, Vec<u8>>) -> Option<Done<String>> + Send + Sync,
>;

#[derive(Clone)]
pub struct Container {
    pub part: Part,
    /// The folder compose.yaml really was in when it was made: which set.
    pub from: PathBuf,
    /// Its part of compose.yaml with the settings filled in.
    pub text: String,
    pub settings: BTreeMap<String, String>,
}

#[derive(Clone)]
pub struct Stored {
    pub names: BTreeSet<String>,
    pub bytes: u64,
    /// False for one that lost power broke. Nothing starts from it.
    pub whole: bool,
    pub kept: bool,
}

#[derive(Clone)]
pub struct Dockers {
    /// It doesn't run, or doesn't answer.
    pub away: bool,
    pub version: String,
    pub containers: Vec<Container>,
    /// Those for one task that are left running, by name: what they were told.
    pub errands: BTreeMap<String, String>,
    /// By id.
    pub images: BTreeMap<String, Stored>,
    /// What `pull` can get, by name: the image's id.
    pub registry: BTreeMap<String, String>,
    pub volumes: BTreeSet<String>,
    /// Where they say they are; [`FOLDER`] but for a test with real files.
    pub folder: PathBuf,
    /// By name: what is in each, of those in the volume that is in use.
    pub databases: BTreeMap<String, Vec<u8>>,
    /// The volume they are in.
    pub in_use: String,
    /// What is in the volumes that PostgreSQL ran on before.
    pub aside: BTreeMap<String, BTreeMap<String, Vec<u8>>>,
    /// Volumes that PostgreSQL doesn't start on, and those on which it starts
    /// and can't read all.
    pub damaged: BTreeSet<String>,
    pub unreadable: BTreeSet<String>,
    pub healthy: Healthy,
    pub starts: Starts,
    pub answers: Vec<Answers>,
    pub works: Vec<Works>,
    pub(super) made: u64,
}

/// Where the made-up Docker keeps its things.
pub const FOLDER: &str = "/var/lib/docker";
/// The volume with the databases, where the settings name no other.
pub const DATABASES: &str = "moose_postgres";

impl Dockers {
    pub(super) fn new() -> Dockers {
        Dockers {
            away: false,
            version: "28.1.1".into(),
            containers: Vec::new(),
            errands: BTreeMap::new(),
            images: BTreeMap::new(),
            registry: BTreeMap::new(),
            volumes: BTreeSet::new(),
            folder: FOLDER.into(),
            databases: BTreeMap::new(),
            in_use: DATABASES.into(),
            aside: BTreeMap::new(),
            damaged: BTreeSet::new(),
            unreadable: BTreeSet::new(),
            healthy: Arc::new(|_| true),
            starts: Arc::new(|_, _| {}),
            answers: Vec::new(),
            works: Vec::new(),
            made: 0,
        }
    }
    /// An image Docker holds, on the disk.
    pub fn add_image(&mut self, id: &str, name: &str) {
        let image = Stored {
            names: BTreeSet::new(),
            bytes: 1_000,
            whole: true,
            kept: true,
        };
        self.images.entry(id.to_string()).or_insert(image);
        self.name(id, name);
    }
    /// What a file of an image holds, for `load`.
    pub fn image_file(id: &str, name: &str) -> Vec<u8> {
        format!("image {id} {name} whole").into_bytes()
    }
    pub fn of_service(&self, service: &str) -> Option<&Container> {
        self.containers.iter().find(|c| c.part.service == service)
    }
    /// Each container there is runs and is well, and there is one at least.
    pub fn all_well(&self) -> bool {
        !self.away
            && !self.containers.is_empty()
            && self.containers.iter().all(|c| c.part.is_well())
    }

    fn name(&mut self, id: &str, name: &str) {
        for image in self.images.values_mut() {
            image.names.remove(name);
        }
        if let Some(image) = self.images.get_mut(id) {
            image.names.insert(name.to_string());
        }
    }
    fn find(&self, name: &str) -> Option<String> {
        if self.images.contains_key(name) {
            return Some(name.to_string());
        }
        self.images
            .iter()
            .find(|(_, image)| image.names.contains(name))
            .map(|(id, _)| id.clone())
    }
    fn run(&mut self, at: usize, now: Moment) {
        let is_database = self.containers[at].part.service == "postgres";
        if is_database {
            let settings = &self.containers[at].settings;
            let volume = settings.get("MOOSE_DATABASE_VOLUME");
            let volume = volume.map_or(DATABASES, String::as_str).to_string();
            if volume != self.in_use {
                let now = self.aside.remove(&volume).unwrap_or_default();
                let before = std::mem::replace(&mut self.databases, now);
                let before_name = std::mem::replace(&mut self.in_use, volume);
                self.aside.insert(before_name, before);
            }
            // As PostgreSQL's image does in an empty folder.
            if self.databases.is_empty() {
                self.databases.insert("moose".into(), Vec::new());
            }
        }
        (self.starts)(&self.containers[at], &mut self.databases);
        let well = (self.healthy)(&self.containers[at])
            && !(is_database && self.damaged.contains(&self.in_use));
        let part = &mut self.containers[at].part;
        (part.running, part.returns, part.started) = (true, false, Some(now));
        (part.health, part.failing) = if well {
            (Some(Health::Well), 0)
        } else {
            (Some(Health::Ill), 4)
        };
    }
    fn end(&mut self, ids: &[&str]) {
        for container in self
            .containers
            .iter_mut()
            .filter(|c| ids.contains(&c.part.id.as_str()))
        {
            (container.part.running, container.part.health) = (false, None);
            container.part.returns = false;
        }
    }
    fn postgres(&self) -> Done {
        match self.of_service("postgres") {
            Some(container) if container.part.is_well() => Ok(()),
            _ => Err(Fault::new(Kind::Away, "The database doesn't run")),
        }
    }
    /// Lost power: what ran starts again with the machine, and an image that
    /// wasn't on the disk yet is broken.
    pub(super) fn cut_power(&mut self, now: Moment) {
        self.errands.clear();
        for image in self.images.values_mut().filter(|image| !image.kept) {
            (image.whole, image.kept) = (false, true);
        }
        for at in 0..self.containers.len() {
            if self.containers[at].part.running {
                self.run(at, now);
            }
        }
    }
}

struct Service {
    name: String,
    image: String,
    text: String,
    settings: BTreeMap<String, String>,
}

impl Service {
    /// Only where it is named, as one with a profile is.
    fn is_apart(&self) -> bool {
        self.text.contains("profiles:")
    }
}

/// The services of the project's files, with the settings filled in.
fn services(world: &World, project: &Project) -> Done<Vec<Service>> {
    let missing = |path: &Path| Fault::new(Kind::Gone, format!("{} isn't there", path.display()));
    let env = world
        .disk
        .text(&project.env)
        .ok_or_else(|| missing(&project.env))?;
    let settings: BTreeMap<String, String> = settings_in(&env)
        .into_iter()
        .map(|(name, value)| (name, value.to_string()))
        .collect();
    let mut found: BTreeMap<String, String> = BTreeMap::new();
    for path in &project.files {
        let text = world.disk.text(path).ok_or_else(|| missing(path))?;
        let mut within = false;
        let mut service = None;
        for line in text
            .lines()
            .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
        {
            let indent = line.len() - line.trim_start().len();
            if indent == 0 {
                (within, service) = (line.trim_end() == "services:", None);
            } else if within && indent == 2 {
                service = line.trim().strip_suffix(':').map(str::to_string);
            } else if let Some(name) = &service {
                let text = found.entry(name.clone()).or_default();
                *text += &format!("{}\n", filled(line, &settings)?);
            }
        }
    }
    let services = found.into_iter().map(|(name, text)| {
        let image = text
            .lines()
            .rev()
            .find_map(|line| line.trim().strip_prefix("image:"))
            .unwrap_or_default();
        Service {
            image: image.trim().to_string(),
            name,
            text,
            settings: settings.clone(),
        }
    });
    let mut services: Vec<Service> = services.collect();
    // The others wait for it.
    services.sort_by_key(|service| service.name != "postgres");
    Ok(services)
}

/// Makes the volumes that the project's files name, where there are none yet.
fn make_volumes(world: &mut World, project: &Project) {
    let env = world.disk.text(&project.env).unwrap_or_default();
    let settings: BTreeMap<String, String> = settings_in(&env)
        .into_iter()
        .map(|(name, value)| (name, value.to_string()))
        .collect();
    for path in &project.files {
        let text = world.disk.text(path).unwrap_or_default();
        let named = text.split_once("\nvolumes:\n").map_or("", |(_, rest)| rest);
        for line in named.lines().take_while(|line| line.starts_with(' ')) {
            if let Some(name) = line.trim().strip_prefix("name: ") {
                let name = filled(name, &settings).expect("a volume's name");
                if world.docker.volumes.insert(name.clone()) {
                    world.disk.set_folder(&volume_folder(&name));
                }
            }
        }
    }
}

/// `${NAME}`, `${NAME:-else}` and `${NAME:?why}`.
fn filled(line: &str, settings: &BTreeMap<String, String>) -> Done<String> {
    let mut out = String::new();
    let mut rest = line;
    while let Some((before, after)) = rest.split_once("${") {
        let (inside, after) = after
            .split_once('}')
            .ok_or_else(|| Fault::damaged("compose.yaml: a ${ without its end"))?;
        let (name, other) = inside.split_once(':').unwrap_or((inside, "-"));
        let value = settings.get(name).filter(|value| !value.is_empty());
        out += before;
        out += match (value, other.strip_prefix('-')) {
            (Some(value), _) => value,
            (None, Some(other)) => other,
            (None, None) => return Err(Fault::failed(format!("The settings have no {name}"))),
        };
        rest = after;
    }
    Ok(out + rest)
}

impl Docker for MadeUp {
    fn about(&self) -> Done<About> {
        self.long("docker about", |w| {
            w.docker_answers()?;
            Ok(About {
                version: w.docker.version.clone(),
                compose: Some("2.35.1".into()),
                folder: FOLDER.into(),
            })
        })
    }
    fn parts(&self) -> Done<Vec<Part>> {
        self.long("docker parts", |w| {
            w.docker_answers()?;
            Ok(w.docker.containers.iter().map(|c| c.part.clone()).collect())
        })
    }
    fn plan(&self, project: &Project) -> Done<Vec<Planned>> {
        self.long("docker plan", |w| {
            w.docker_answers()?;
            let meant = |s: &Service| !s.is_apart();
            let plan = |s: Service| Planned {
                service: s.name,
                image: s.image,
                hash: Sum::of(s.text.as_bytes()).sha256,
            };
            Ok(services(w, project)?
                .into_iter()
                .filter(meant)
                .map(plan)
                .collect())
        })
    }
    fn up(&self, project: &Project, how: &Up) -> Done {
        self.long(format!("docker up {}", how.services.join(" ")), |w| {
            w.docker_answers()?;
            let wanted = services(w, project)?;
            make_volumes(w, project);
            if let Some(name) = how
                .services
                .iter()
                .find(|name| !wanted.iter().any(|s| s.name == **name))
            {
                return Err(Fault::failed(format!("No such service: {name}")));
            }
            if how.tidy {
                w.docker
                    .containers
                    .retain(|c| wanted.iter().any(|s| s.name == c.part.service));
            }
            let from = project
                .files
                .first()
                .map(|file| w.disk.real(file))
                .unwrap_or_default();
            let from = from.parent().unwrap_or(Path::new("/")).to_path_buf();
            for service in wanted.into_iter().filter(|s| match how.services {
                [] => !s.is_apart(),
                named => named.contains(&s.name.as_str()),
            }) {
                let hash = Sum::of(service.text.as_bytes()).sha256;
                let id = w.docker.find(&service.image);
                let id = id.filter(|id| w.docker.images[id].whole);
                let id =
                    id.ok_or_else(|| Fault::failed(format!("No such image: {}", service.image)))?;
                let now = w.now;
                let docker = &mut w.docker;
                let there = docker
                    .containers
                    .iter()
                    .position(|c| c.part.service == service.name);
                let same = there.filter(|at| {
                    let part = &docker.containers[*at].part;
                    !how.anew && part.hash == hash && part.image_id == id
                });
                let at = same.unwrap_or_else(|| {
                    docker.containers.retain(|c| c.part.service != service.name);
                    docker.made += 1;
                    let part = Part {
                        id: format!("container-{}", docker.made),
                        service: service.name,
                        image_id: id,
                        image: service.image,
                        running: false,
                        health: None,
                        failing: 0,
                        started: None,
                        returns: false,
                        restarts: 0,
                        ended_with: 0,
                        hash,
                    };
                    docker.containers.push(Container {
                        part,
                        from: from.clone(),
                        text: service.text,
                        settings: service.settings,
                    });
                    docker.containers.len() - 1
                });
                if !how.only_make && !docker.containers[at].part.running {
                    docker.run(at, now);
                }
            }
            if let Some(patience) = how.wait {
                let named = |c: &&Container| {
                    how.services.is_empty() || how.services.contains(&c.part.service.as_str())
                };
                if let Some(ill) = w
                    .docker
                    .containers
                    .iter()
                    .filter(named)
                    .find(|c| !c.part.is_well())
                {
                    let what = format!("{} didn't get well in time", ill.part.service);
                    w.pass(patience);
                    return Err(Fault::new(Kind::Slow, what));
                }
            }
            Ok(())
        })
    }
    fn down(&self) -> Done {
        self.long("docker down", |w| {
            w.docker_answers()?;
            w.docker.containers.clear();
            Ok(())
        })
    }
    fn start(&self, ids: &[&str]) -> Done {
        self.long("docker start", |w| {
            w.docker_answers()?;
            for at in 0..w.docker.containers.len() {
                let part = &w.docker.containers[at].part;
                if ids.contains(&part.id.as_str()) && !part.running {
                    w.docker.run(at, w.now);
                }
            }
            Ok(())
        })
    }
    fn stop(&self, ids: &[&str], _patience: Duration) -> Done {
        self.long("docker stop", |w| {
            w.docker_answers()?;
            w.docker.end(ids);
            Ok(())
        })
    }
    fn restart(&self, id: &str, _patience: Duration) -> Done {
        self.long("docker restart", |w| {
            w.docker_answers()?;
            let at = w.docker.containers.iter().position(|c| c.part.id == id);
            w.docker
                .run(at.ok_or_else(|| Fault::failed("No such container"))?, w.now);
            Ok(())
        })
    }
    fn remove(&self, ids: &[&str]) -> Done {
        self.long("docker rm", |w| {
            w.docker_answers()?;
            w.docker
                .containers
                .retain(|c| !ids.contains(&c.part.id.as_str()));
            Ok(())
        })
    }
    fn exec(&self, id: &str, args: &[&str], input: &[u8], most: usize) -> Done<String> {
        let name = format!("docker exec {}", args.join(" "));
        self.long(name, |w| {
            w.docker_answers()?;
            secret_free(w, &args.join(" "), "an argument");
            if !w
                .docker
                .containers
                .iter()
                .any(|c| c.part.id == id && c.part.running)
            {
                return Err(Fault::failed("That container doesn't run"));
            }
            w.docker.answer(args, input, most)
        })
    }
    fn setting(&self, id: &str, name: &str) -> Done<Option<Secret>> {
        self.long("docker setting", |w| {
            w.docker_answers()?;
            let container = w.docker.containers.iter().find(|c| c.part.id == id);
            let container = container.ok_or_else(|| Fault::failed("No such container"))?;
            Ok(container
                .settings
                .get(name)
                .map(|value| Secret::new(value.clone())))
        })
    }
    fn logs(
        &self,
        id: &str,
        _since: Option<Moment>,
        _last: Option<u32>,
        _follow: bool,
        out: Sink,
    ) -> Done {
        let said = self.long("docker logs", |w| {
            w.docker_answers()?;
            w.docker.answer(&["logs", id], b"", usize::MAX)
        })?;
        Ok(out.write_all(said.as_bytes())?)
    }
    fn run_service(
        &self,
        project: &Project,
        service: &str,
        args: &[&str],
        most: usize,
    ) -> Done<String> {
        self.long(format!("docker run {service} {}", args.join(" ")), |w| {
            w.docker_answers()?;
            secret_free(w, &args.join(" "), "an argument");
            let all = services(w, project)?;
            if !all.iter().any(|s| s.name == service) {
                return Err(Fault::failed(format!("No such service: {service}")));
            }
            make_volumes(w, project);
            w.docker.answer(args, b"", most)
        })
    }
    fn run(&self, errand: &Errand, most: usize) -> Done<String> {
        self.long(
            format!("docker run {} {}", errand.image, errand.args.join(" ")),
            |w| {
                w.docker_answers()?;
                secret_free(w, &errand.args.join(" "), "an argument");
                let id = w
                    .docker
                    .find(errand.image)
                    .filter(|id| w.docker.images[id].whole);
                id.ok_or_else(|| Fault::failed(format!("No such image: {}", errand.image)))?;
                w.docker.answer(errand.args, b"", most)
            },
        )
    }
    fn run_on(&self, name: &str, errand: &Errand) -> Done {
        self.long(format!("docker run -d {name}"), |w| {
            w.docker_answers()?;
            secret_free(w, &errand.args.join(" "), "an argument");
            w.docker
                .errands
                .insert(name.to_string(), errand.args.join(" "));
            Ok(())
        })
    }
    fn remove_named(&self, name: &str) -> Done {
        self.long(format!("docker rm {name}"), |w| {
            w.docker_answers()?;
            w.docker.errands.remove(name);
            Ok(())
        })
    }
    fn images(&self) -> Done<Vec<Image>> {
        self.long("docker images", |w| {
            w.docker_answers()?;
            Ok(w.docker
                .images
                .iter()
                .map(|(id, image)| shown(id, image))
                .collect())
        })
    }
    fn image(&self, name: &str) -> Done<Option<Image>> {
        self.long("docker image", |w| {
            w.docker_answers()?;
            Ok(w.docker
                .find(name)
                .map(|id| shown(&id, &w.docker.images[&id])))
        })
    }
    fn load(&self, file: &Path) -> Done {
        self.long("docker load", |w| {
            w.docker_answers()?;
            let text = w
                .disk
                .text(file)
                .ok_or_else(|| Fault::new(Kind::Gone, "No such file"))?;
            let ["image", id, name, "whole"] = text.split(' ').collect::<Vec<_>>()[..] else {
                return Err(Fault::damaged("That file holds no image"));
            };
            if w.disk.full {
                return Err(Fault::new(Kind::Full, "No space left on the disk"));
            }
            let image = Stored {
                names: BTreeSet::new(),
                bytes: 1_000,
                whole: true,
                kept: false,
            };
            // One that is there and broken stays so, as with Docker itself.
            w.docker.images.entry(id.to_string()).or_insert(image);
            w.docker.name(id, name);
            Ok(())
        })
    }
    fn pull(&self, name: &str) -> Done {
        self.long(format!("docker pull {name}"), |w| {
            w.docker_answers()?;
            let id = w
                .docker
                .registry
                .get(name)
                .cloned()
                .ok_or_else(|| Fault::new(Kind::Gone, format!("No such image: {name}")))?;
            let image = Stored {
                names: BTreeSet::new(),
                bytes: 1_000,
                whole: true,
                kept: false,
            };
            w.docker.images.entry(id.clone()).or_insert(image);
            w.docker.name(&id, name);
            Ok(())
        })
    }
    fn name_image(&self, from: &str, name: &str) -> Done {
        self.long(format!("docker tag {name}"), |w| {
            w.docker_answers()?;
            let id = w
                .docker
                .find(from)
                .ok_or_else(|| Fault::new(Kind::Gone, format!("No such image: {from}")))?;
            w.docker.name(&id, name);
            Ok(())
        })
    }
    fn remove_image(&self, name: &str) -> Done {
        self.long(format!("docker rmi {name}"), |w| {
            w.docker_answers()?;
            let Some(id) = w.docker.find(name) else {
                return Ok(());
            };
            let used = w.docker.containers.iter().any(|c| c.part.image_id == id);
            let image = w.docker.images.get_mut(&id).expect("it was found");
            if used && (image.names.len() <= 1 || name == id) {
                return Err(Fault::failed(format!("The image {name} is in use")));
            }
            image.names.remove(name);
            if image.names.is_empty() || name == id {
                w.docker.images.remove(&id);
            }
            Ok(())
        })
    }
    fn volume(&self, name: &str) -> Done<Option<PathBuf>> {
        self.long("docker volume", |w| {
            w.docker_answers()?;
            let folder = w.docker.folder.join("volumes").join(name).join("_data");
            Ok(w.docker.volumes.contains(name).then_some(folder))
        })
    }
    fn volumes(&self) -> Done<Vec<String>> {
        self.long("docker volume ls", |w| {
            w.docker_answers()?;
            Ok(w.docker.volumes.iter().cloned().collect())
        })
    }
    fn remove_volume(&self, name: &str) -> Done {
        self.long(format!("docker volume rm {name}"), |w| {
            w.docker_answers()?;
            if w.docker
                .containers
                .iter()
                .any(|c| c.part.service == "postgres")
                && w.docker.in_use == name
            {
                return Err(Fault::failed(format!("The volume {name} is in use")));
            }
            w.docker.volumes.remove(name);
            w.docker.aside.remove(name);
            if w.docker.in_use == name {
                w.docker.databases.clear();
            }
            w.disk.remove(&volume_folder(name), true)
        })
    }
}

pub fn volume_folder(name: &str) -> PathBuf {
    Path::new(FOLDER).join("volumes").join(name).join("_data")
}

fn shown(id: &str, image: &Stored) -> Image {
    Image {
        id: id.to_string(),
        names: image.names.iter().cloned().collect(),
        bytes: image.bytes,
    }
}

impl Dockers {
    fn answer(&mut self, args: &[&str], input: &[u8], most: usize) -> Done<String> {
        let (works, databases) = (&self.works, &mut self.databases);
        let worked = works.iter().find_map(|works| works(args, input, databases));
        let answer =
            worked.or_else(|| self.answers.iter().find_map(|answers| answers(args, input)));
        let answer = answer.unwrap_or_else(|| {
            Err(Fault::failed(format!(
                "Nothing made up answers to: {}",
                args.join(" ")
            )))
        })?;
        if answer.len() > most {
            Err(crate::pipe::too_big(most as u64))
        } else {
            Ok(answer)
        }
    }
}

// ---- PostgreSQL ----

const DUMP: &[u8] = b"PGDMP\n";
const END: &[u8] = b"\nend of dump";

/// What `dump` gives for a database that holds this.
pub fn dump_of(content: &[u8]) -> Vec<u8> {
    [DUMP, content, END].concat()
}

fn undumped(dump: &[u8]) -> Done<Vec<u8>> {
    let content = dump
        .strip_prefix(DUMP)
        .and_then(|rest| rest.strip_suffix(END));
    content
        .map(<[u8]>::to_vec)
        .ok_or_else(|| Fault::damaged("The dump isn't whole"))
}

impl Databases for MadeUp {
    fn answers(&self) -> Done<bool> {
        self.long("database answers", |w| {
            w.docker_answers()?;
            Ok(w.docker.postgres().is_ok())
        })
    }
    fn list(&self) -> Done<Vec<Database>> {
        self.database("list", |w| {
            let database = |(name, content): (&String, &Vec<u8>)| Database {
                name: name.clone(),
                bytes: content.len() as u64,
                whole: true,
            };
            Ok(w.docker.databases.iter().map(database).collect())
        })
    }
    fn dump(&self, name: &str, without: &[&str], out: Sink) -> Done {
        let dump = self.database(&format!("dump {name} without {}", without.join(" ")), |w| {
            if w.docker.unreadable.contains(&w.docker.in_use) {
                return Err(Fault::failed("invalid page in block 7"));
            }
            w.docker
                .databases
                .get(name)
                .map(|content| dump_of(content))
                .ok_or_else(|| no_database(name))
        })?;
        // In two parts, so that what takes it can break in between.
        let (first, second) = dump.split_at(dump.len() / 2);
        out.write_all(first)?;
        Ok(out.write_all(second)?)
    }
    fn read_through(&self) -> Done<Box<dyn Out>> {
        self.database("read through", |_| Ok(()))?;
        Ok(Box::new(Into {
            world: self.clone(),
            data: Vec::new(),
            name: None,
        }))
    }
    fn create(&self, name: &str) -> Done {
        self.database(&format!("create {name}"), |w| {
            if w.docker.databases.contains_key(name) {
                return Err(Fault::new(
                    Kind::There,
                    format!("The database {name} is there already"),
                ));
            }
            w.docker.databases.insert(name.to_string(), Vec::new());
            Ok(())
        })
    }
    fn copy(&self, from: &str, to: &str) -> Done {
        self.database(&format!("copy {from} to {to}"), |w| {
            no_server(w);
            if w.disk.full {
                return Err(Fault::new(Kind::Full, "No space left on the disk"));
            }
            let content = w.docker.databases.get(from).cloned();
            let content = content.ok_or_else(|| no_database(from))?;
            if w.docker.databases.contains_key(to) {
                return Err(Fault::new(
                    Kind::There,
                    format!("The database {to} is there already"),
                ));
            }
            w.docker.databases.insert(to.to_string(), content);
            Ok(())
        })
    }
    fn load(&self, name: &str) -> Done<Box<dyn Out>> {
        self.database(&format!("load {name}"), |w| {
            match w.docker.databases.contains_key(name) {
                true => Ok(()),
                false => Err(no_database(name)),
            }
        })?;
        Ok(Box::new(Into {
            world: self.clone(),
            data: Vec::new(),
            name: Some(name.to_string()),
        }))
    }
    fn remove(&self, name: &str) -> Done {
        self.database(&format!("drop {name}"), |w| {
            w.docker.databases.remove(name);
            Ok(())
        })
    }
    fn rename(&self, pairs: &[(&str, &str)]) -> Done {
        let names: Vec<String> = pairs
            .iter()
            .map(|(from, to)| format!("{from} to {to}"))
            .collect();
        self.database(&format!("rename {}", names.join(", ")), |w| {
            no_server(w);
            let mut after = w.docker.databases.clone();
            for (from, to) in pairs {
                let content = after.remove(*from).ok_or_else(|| no_database(from))?;
                if after.insert(to.to_string(), content).is_some() {
                    return Err(Fault::new(
                        Kind::There,
                        format!("The database {to} is there already"),
                    ));
                }
            }
            w.docker.databases = after;
            Ok(())
        })
    }
    fn ask(&self, name: &str, sql: &str) -> Done<String> {
        self.database(&format!("ask {name}"), |w| {
            w.docker.answer(&["sql", name], sql.as_bytes(), usize::MAX)
        })
    }
}

fn no_database(name: &str) -> Fault {
    Fault::new(Kind::Gone, format!("There is no database {name}"))
}

/// A server that runs while its database becomes another one writes into
/// whichever it finds.
fn no_server(w: &mut World) {
    if w.docker
        .of_service("moosed")
        .is_some_and(|c| c.part.running)
    {
        w.leaks
            .push("a server ran while its database changed".into());
    }
}

impl MadeUp {
    fn database<T>(&self, name: &str, act: impl FnOnce(&mut World) -> Done<T>) -> Done<T> {
        self.long(format!("database {name}"), |w| {
            w.docker_answers()?;
            w.docker.postgres()?;
            act(w)
        })
    }
}

/// A program in the database's container that takes a dump.
struct Into {
    world: MadeUp,
    data: Vec<u8>,
    /// None: it is only read through.
    name: Option<String>,
}

impl Write for Into {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.data.extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Out for Into {
    fn finish(self: Box<Self>) -> Done {
        let doing = if self.name.is_some() {
            "end of load"
        } else {
            "end of read through"
        };
        self.world.database(doing, |w| {
            let content = undumped(&self.data)?;
            if let Some(name) = &self.name {
                w.docker.databases.insert(name.clone(), content);
            }
            Ok(())
        })
    }
}
