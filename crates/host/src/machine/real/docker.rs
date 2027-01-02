//! Docker by its own command line, and Compose. What it prints is JSON where it
//! can be.

use super::program::{Ending, Program};
use crate::{
    fault::{Done, Fault, Kind},
    machine::{
        About, Docker, Errand, Health, Image, PROJECT, Part, Planned, Project, Secret, Stop, Up,
        settings_in,
    },
    pipe::{Out, Sink},
    time::Moment,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Duration,
};

/// For a question, which Docker answers at once or not at all.
const SOON: Duration = Duration::from_secs(60);
/// For what moves much data.
const LONG: Duration = Duration::from_secs(3 * 3_600);
/// Of an answer in JSON.
const MOST: usize = 16 << 20;

#[derive(Clone)]
pub struct RealDocker {
    pub stop: Stop,
}

/// What a container's or Compose's words mean. Values of the settings are
/// taken out: Compose repeats a line it can't read.
fn judge(what: &str, ending: &Ending, settings: Option<&Path>) -> Done {
    if ending.status.success() {
        return Ok(());
    }
    let said = &ending.said;
    let has = |words: &[&str]| words.iter().any(|word| said.contains(word));
    let kind = if has(&[
        "Cannot connect to the Docker daemon",
        "error during connect",
        "connection refused",
    ]) {
        Kind::Away
    } else if has(&["no space left on device", "No space left on device"]) {
        Kind::Full
    } else if has(&[
        "No such image",
        "No such container",
        "no such volume",
        "manifest unknown",
        "not found",
    ]) {
        Kind::Gone
    } else if has(&[
        "timeout exceeded",
        "is unhealthy",
        "context deadline exceeded",
    ]) {
        Kind::Slow
    } else {
        Kind::Failed
    };
    Err(Fault::new(
        kind,
        format!(
            "{what}: {}",
            without_settings(&ending.last_line(), settings)
        ),
    ))
}

fn without_settings(text: &str, settings: Option<&Path>) -> String {
    let Some(path) = settings else {
        return text.to_string();
    };
    // Where they can't be read, nothing can be taken out.
    let Ok(all) = std::fs::read_to_string(path) else {
        return "it failed, and its words may hold a secret".to_string();
    };
    hide(text, &all)
}

pub(super) fn hide(text: &str, settings: &str) -> String {
    let mut text = text.to_string();
    let lines = settings
        .lines()
        .map(|line| Secret::new(line.trim().to_string()));
    for value in settings_in(settings)
        .into_values()
        .chain(lines)
        .filter(|value| value.len() >= 6)
    {
        text = text.replace(value.as_str(), "***");
    }
    text
}

fn json(text: &str) -> Done<Value> {
    serde_json::from_str(text)
        .map_err(|_| Fault::damaged("Docker's answer isn't what it should be"))
}

fn text(value: &Value, path: &str) -> String {
    value
        .pointer(path)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn number(value: &Value, path: &str) -> u64 {
    value
        .pointer(path)
        .and_then(Value::as_u64)
        .unwrap_or_default()
}

/// One container out of `docker inspect`.
pub(super) fn part_of(value: &Value) -> Part {
    let label = |name: &str| {
        value["Config"]["Labels"][name]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };
    let health = match value
        .pointer("/State/Health/Status")
        .and_then(Value::as_str)
    {
        Some("healthy") => Some(Health::Well),
        Some("unhealthy") => Some(Health::Ill),
        Some("starting") => Some(Health::Starting),
        _ => None,
    };
    Part {
        id: text(value, "/Id"),
        service: label("com.docker.compose.service"),
        image_id: text(value, "/Image"),
        image: text(value, "/Config/Image"),
        running: text(value, "/State/Status") == "running",
        returns: text(value, "/State/Status") == "restarting",
        health,
        failing: number(value, "/State/Health/FailingStreak") as u32,
        // Never started is the year 1.
        started: Moment::from_iso(&text(value, "/State/StartedAt")).filter(|at| at.0 > 0),
        restarts: number(value, "/RestartCount") as u32,
        ended_with: value
            .pointer("/State/ExitCode")
            .and_then(Value::as_i64)
            .unwrap_or_default() as i32,
        hash: label("com.docker.compose.config-hash"),
    }
}

/// The services out of `config --format json` and `config --hash *`.
pub(super) fn plan_of(config: &str, hashes: &str) -> Done<Vec<Planned>> {
    let config = json(config)?;
    let hashes: BTreeMap<&str, &str> = hashes
        .lines()
        .filter_map(|line| line.trim().split_once(' '))
        .collect();
    let services = config["services"]
        .as_object()
        .ok_or_else(|| Fault::damaged("compose.yaml has no services"))?;
    let planned = services.iter().map(|(service, value)| Planned {
        service: service.clone(),
        image: value["image"].as_str().unwrap_or_default().to_string(),
        hash: hashes
            .get(service.as_str())
            .unwrap_or(&"")
            .trim()
            .to_string(),
    });
    Ok(planned.collect())
}

pub(super) fn compose_args(project: &Project) -> Vec<String> {
    let path = |path: &Path| path.display().to_string();
    let mut args = vec!["compose".into(), "-p".into(), PROJECT.into()];
    args.extend([
        "--project-directory".into(),
        path(&project.folder),
        "--env-file".into(),
        path(&project.env),
    ]);
    args.extend(
        project
            .files
            .iter()
            .flat_map(|file| ["-f".into(), path(file)]),
    );
    args
}

pub(super) fn up_args(how: &Up) -> Vec<String> {
    let mut args: Vec<String> = ["up", "--pull", "never"].map(String::from).to_vec();
    if how.only_make {
        args.push("--no-start".into());
    } else {
        args.push("-d".into());
    }
    if let Some(patience) = how.wait.filter(|_| !how.only_make) {
        args.extend([
            "--wait".into(),
            "--wait-timeout".into(),
            patience.as_secs().max(1).to_string(),
        ]);
    }
    for (wanted, word) in [
        (how.alone, "--no-deps"),
        (how.anew, "--force-recreate"),
        (how.tidy, "--remove-orphans"),
    ] {
        if wanted {
            args.push(word.into());
        }
    }
    args.extend(how.services.iter().map(|service| service.to_string()));
    args
}

pub(super) fn errand_args(errand: &Errand) -> Vec<String> {
    let mut args = vec![
        "--pull".into(),
        "never".into(),
        "--network".into(),
        errand.network.unwrap_or("none").into(),
    ];
    args.extend(
        errand
            .ports
            .iter()
            .flat_map(|port| ["-p".into(), port.to_string()]),
    );
    if let Some(env) = errand.env {
        args.extend(["--env-file".into(), env.display().to_string()]);
    }
    if let Some(program) = errand.program {
        args.extend(["--entrypoint".into(), program.into()]);
    }
    args.push(errand.image.into());
    args.extend(errand.args.iter().map(|arg| arg.to_string()));
    args
}

impl RealDocker {
    fn ask<A: AsRef<std::ffi::OsStr>>(
        &self,
        what: &str,
        args: impl IntoIterator<Item = A>,
        limit: Duration,
        most: usize,
    ) -> Done<String> {
        self.end(what, Program::new("docker", args).limit(limit), None, most)
    }
    fn end(
        &self,
        what: &str,
        program: Program,
        settings: Option<&Path>,
        most: usize,
    ) -> Done<String> {
        let (ending, data) = program.read(&self.stop, most)?;
        judge(what, &ending, settings)?;
        Ok(String::from_utf8_lossy(&data).into_owned())
    }
    fn compose(
        &self,
        project: &Project,
        args: &[String],
        limit: Duration,
        most: usize,
    ) -> Done<String> {
        let program = Program::new("docker", compose_args(project))
            .args(args)
            .folder(&project.folder)
            .limit(limit);
        self.end("Docker Compose", program, Some(&project.env), most)
    }
    fn inspect(&self, id: &str) -> Done<Value> {
        let all = json(&self.ask("Docker", ["container", "inspect", id], SOON, MOST)?)?;
        all.get(0)
            .cloned()
            .ok_or_else(|| Fault::new(Kind::Gone, "There is no such container"))
    }
    /// A program in a container, with its stdout into `out`.
    pub fn exec_into(&self, id: &str, args: &[&str], out: Sink) -> Done {
        let program = Program::new("docker", ["exec", id]).args(args).limit(LONG);
        judge(
            args.first().unwrap_or(&"docker"),
            &program.pour(&self.stop, out)?,
            None,
        )
    }
    /// A program in a container that takes data.
    pub fn exec_taking(&self, id: &str, args: &[&str]) -> Done<Box<dyn Out>> {
        Program::new("docker", ["exec", "-i", id])
            .args(args)
            .taking(&self.stop, None, |what, ending| judge(what, ending, None))
    }
}

/// `xargs -r`: nothing to do for none.
fn with_ids<'a>(words: &[&'a str], ids: &[&'a str]) -> Option<Vec<&'a str>> {
    (!ids.is_empty()).then(|| [words, ids].concat())
}

impl Docker for RealDocker {
    fn about(&self) -> Done<About> {
        let info = json(&self.ask("Docker", ["info", "--format", "{{json .}}"], SOON, MOST)?)?;
        // It answers also when only the program is there, and not what it asks.
        let version = text(&info, "/ServerVersion");
        if version.is_empty() {
            return Err(Fault::new(Kind::Away, "Docker doesn't run"));
        }
        let compose = self.ask(
            "Docker Compose",
            ["compose", "version", "--short"],
            SOON,
            1_000,
        );
        let compose = match compose {
            Err(fault) if fault.is(Kind::Stopped) => return Err(fault),
            compose => compose
                .ok()
                .map(|version| version.trim().trim_start_matches('v').to_string()),
        };
        Ok(About {
            version,
            compose,
            folder: PathBuf::from(text(&info, "/DockerRootDir")),
        })
    }
    fn parts(&self) -> Done<Vec<Part>> {
        let (of, one_off) = (
            format!("label=com.docker.compose.project={PROJECT}"),
            "label=com.docker.compose.oneoff=False",
        );
        let ids = self.ask(
            "Docker",
            [
                "ps",
                "-aq",
                "--no-trunc",
                "--filter",
                &of,
                "--filter",
                one_off,
            ],
            SOON,
            MOST,
        )?;
        let ids: Vec<&str> = ids.lines().collect();
        let Some(args) = with_ids(&["container", "inspect"], &ids) else {
            return Ok(Vec::new());
        };
        // One that went in between makes it say so, beside all the others.
        let (ending, data) = Program::new("docker", args)
            .limit(SOON)
            .read(&self.stop, MOST)?;
        let all = json(&String::from_utf8_lossy(&data));
        match (judge("Docker", &ending, None), all) {
            (Err(fault), _) if !fault.is(Kind::Gone) => Err(fault),
            (_, all) => Ok(all?
                .as_array()
                .map(|all| all.iter().map(part_of).collect())
                .unwrap_or_default()),
        }
    }
    fn plan(&self, project: &Project) -> Done<Vec<Planned>> {
        let ask = |args: &[&str]| {
            self.compose(
                project,
                &args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>(),
                SOON,
                MOST,
            )
        };
        let config = Secret::new(ask(&["config", "--format", "json"])?);
        plan_of(&config, &ask(&["config", "--hash", "*"])?)
    }
    fn up(&self, project: &Project, how: &Up) -> Done {
        let limit = how.wait.unwrap_or_default() + Duration::from_secs(600);
        self.compose(project, &up_args(how), limit, MOST).map(drop)
    }
    fn down(&self) -> Done {
        let of = format!("label=com.docker.compose.project={PROJECT}");
        let ids = self.ask(
            "Docker",
            ["ps", "-aq", "--no-trunc", "--filter", &of],
            SOON,
            MOST,
        )?;
        if let Some(args) = with_ids(&["rm", "-fv"], &ids.lines().collect::<Vec<_>>()) {
            self.ask("Docker", args, Duration::from_secs(600), MOST)?;
        }
        let networks = ["network", "ls", "-q", "--filter", &of];
        let networks = self.ask("Docker", networks, SOON, MOST)?;
        if let Some(args) = with_ids(&["network", "rm"], &networks.lines().collect::<Vec<_>>()) {
            self.ask("Docker", args, SOON, MOST)?;
        }
        Ok(())
    }
    fn start(&self, ids: &[&str]) -> Done {
        with_ids(&["start"], ids).map_or(Ok(()), |args| {
            self.ask("Docker", args, LONG, MOST).map(drop)
        })
    }
    fn stop(&self, ids: &[&str], patience: Duration) -> Done {
        let seconds = patience.as_secs().to_string();
        with_ids(&["stop", "-t", &seconds], ids).map_or(Ok(()), |args| {
            self.ask("Docker", args, patience + SOON, MOST).map(drop)
        })
    }
    fn restart(&self, id: &str, patience: Duration) -> Done {
        self.ask(
            "Docker",
            ["restart", "-t", &patience.as_secs().to_string(), id],
            patience + SOON,
            MOST,
        )
        .map(drop)
    }
    fn remove(&self, ids: &[&str]) -> Done {
        with_ids(&["rm", "-f"], ids).map_or(Ok(()), |args| {
            self.ask("Docker", args, SOON, MOST).map(drop)
        })
    }
    fn exec(&self, id: &str, args: &[&str], input: &[u8], most: usize) -> Done<String> {
        let how: &[&str] = if input.is_empty() {
            &["exec", id]
        } else {
            &["exec", "-i", id]
        };
        let program = Program::new("docker", how)
            .args(args)
            .input(input)
            .limit(LONG);
        self.end(args.first().unwrap_or(&"docker"), program, None, most)
    }
    fn setting(&self, id: &str, name: &str) -> Done<Option<Secret>> {
        let container = self.inspect(id)?;
        let env = container["Config"]["Env"].as_array();
        let value = env
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .find_map(|line| line.strip_prefix(name)?.strip_prefix('='));
        Ok(value.map(|value| Secret::new(value.to_string())))
    }
    fn logs(
        &self,
        id: &str,
        since: Option<Moment>,
        last: Option<u32>,
        follow: bool,
        out: Sink,
    ) -> Done {
        let mut args = vec!["logs".to_string()];
        args.extend(
            since
                .iter()
                .flat_map(|since| ["--since".into(), since.iso()]),
        );
        args.extend(
            last.iter()
                .flat_map(|last| ["--tail".into(), last.to_string()]),
        );
        args.extend(follow.then(|| "-f".to_string()));
        args.push(id.to_string());
        // A container's stderr is its log too, line by line with the other.
        let program = Program::new("docker", args).all_to_stdout();
        let ending = if follow {
            program.pour(&self.stop, out)
        } else {
            program.limit(LONG).pour(&self.stop, out)
        }?;
        judge("Docker", &ending, None)
    }
    fn run_service(
        &self,
        project: &Project,
        service: &str,
        args: &[&str],
        most: usize,
    ) -> Done<String> {
        let words = ["run", "--rm", "--no-deps", "-T", service];
        let words: Vec<String> = words
            .iter()
            .chain(args)
            .map(|word| word.to_string())
            .collect();
        self.compose(project, &words, LONG, most)
    }
    fn run(&self, errand: &Errand, most: usize) -> Done<String> {
        let program = Program::new("docker", ["run", "--rm"])
            .args(errand_args(errand))
            .limit(LONG);
        self.end("Docker", program, errand.env, most)
    }
    fn run_on(&self, name: &str, errand: &Errand) -> Done {
        self.remove_named(name)?;
        let program = Program::new("docker", ["run", "-d", "--rm", "--name", name])
            .args(errand_args(errand))
            .limit(SOON);
        self.end("Docker", program, errand.env, MOST).map(drop)
    }
    fn remove_named(&self, name: &str) -> Done {
        match self.ask("Docker", ["rm", "-f", name], SOON, MOST) {
            Err(fault) if fault.is(Kind::Gone) => Ok(()),
            done => done.map(drop),
        }
    }
    fn images(&self) -> Done<Vec<Image>> {
        let ids = self.ask("Docker", ["images", "-q", "--no-trunc"], SOON, MOST)?;
        let mut ids: Vec<&str> = ids.lines().collect();
        ids.sort_unstable();
        ids.dedup();
        let Some(args) = with_ids(&["image", "inspect"], &ids) else {
            return Ok(Vec::new());
        };
        let all = json(&self.ask("Docker", args, SOON, MOST)?)?;
        Ok(all
            .as_array()
            .map(|all| all.iter().map(image_of).collect())
            .unwrap_or_default())
    }
    fn image(&self, name: &str) -> Done<Option<Image>> {
        match self.ask("Docker", ["image", "inspect", name], SOON, MOST) {
            Err(fault) if fault.is(Kind::Gone) => Ok(None),
            answer => Ok(json(&answer?)?.get(0).map(image_of)),
        }
    }
    fn load(&self, file: &Path) -> Done {
        let file = file.display().to_string();
        self.ask(
            "Docker couldn't load the image",
            ["load", "-q", "-i", &file],
            LONG,
            MOST,
        )
        .map(drop)
    }
    fn pull(&self, name: &str) -> Done {
        self.ask(
            "Docker couldn't fetch an image",
            ["pull", "-q", name],
            LONG,
            MOST,
        )
        .map(drop)
    }
    fn name_image(&self, from: &str, name: &str) -> Done {
        self.ask("Docker", ["tag", from, name], SOON, MOST)
            .map(drop)
    }
    fn remove_image(&self, name: &str) -> Done {
        match self.ask("Docker", ["rmi", name], SOON, MOST) {
            Err(fault) if fault.is(Kind::Gone) => Ok(()),
            done => done.map(drop),
        }
    }
    fn volume(&self, name: &str) -> Done<Option<PathBuf>> {
        match self.ask(
            "Docker",
            ["volume", "inspect", "--format", "{{.Mountpoint}}", name],
            SOON,
            10_000,
        ) {
            Err(fault) if fault.is(Kind::Gone) => Ok(None),
            answer => Ok(Some(answer?.trim_end_matches('\n').into())),
        }
    }
    fn volumes(&self) -> Done<Vec<String>> {
        let of = format!("label=com.docker.compose.project={PROJECT}");
        let names = self.ask(
            "Docker",
            ["volume", "ls", "-q", "--filter", &of],
            SOON,
            MOST,
        )?;
        Ok(names.lines().map(str::to_string).collect())
    }
    fn remove_volume(&self, name: &str) -> Done {
        match self.ask("Docker", ["volume", "rm", name], SOON, MOST) {
            Err(fault) if fault.is(Kind::Gone) => Ok(()),
            done => done.map(drop),
        }
    }
}

fn image_of(value: &Value) -> Image {
    let names = value["RepoTags"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    Image {
        id: text(value, "/Id"),
        names: names.map(str::to_string).collect(),
        bytes: number(value, "/Size"),
    }
}
