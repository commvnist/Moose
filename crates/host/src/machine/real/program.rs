//! Starts other programs: by a list of arguments, never through a shell, with
//! an environment of its own making, and in a process group of their own, so
//! that Ctrl-C at the terminal reaches only this program.

use crate::{
    fault::{Done, Fault, Kind},
    machine::Stop,
    pipe::{Out, Sink},
};
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::{fd::OwnedFd, unix::process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, ExitStatus, Stdio},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// All that a program gets of the environment, besides PATH and the language.
/// So nothing set in a shell changes what Docker does.
const KEPT: [&str; 9] = [
    "HOME",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "all_proxy",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "ALL_PROXY",
];
const PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:/snap/bin";
/// Of what a program says to stderr, the last so many bytes are kept.
const SAID: usize = 16 << 10;
/// After TERM, how long a program has to end.
const GRACE: Duration = Duration::from_secs(10);

/// A program about to be started. Its arguments can be read by everybody on
/// the machine, so what is secret goes in by stdin.
pub struct Program {
    command: Command,
    name: String,
    input: Vec<u8>,
    limit: Option<Duration>,
    /// Its stderr goes where its stdout does.
    together: bool,
}

/// How a program ended, and what it said to stderr.
pub struct Ending {
    pub status: ExitStatus,
    pub said: String,
}

impl Ending {
    /// The last line it said, for a person.
    pub fn last_line(&self) -> String {
        let line = self.said.lines().rev().find(|line| !line.trim().is_empty());
        line.map_or_else(
            || format!("it ended with {}", self.status),
            |line| line.trim().to_string(),
        )
    }
}

/// Gives a fresh command its environment.
pub fn environment(command: &mut Command) {
    command.env_clear().env("PATH", PATH).env("LC_ALL", "C");
    for name in KEPT {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
}

impl Program {
    pub fn new<A: AsRef<std::ffi::OsStr>>(
        program: impl AsRef<Path>,
        args: impl IntoIterator<Item = A>,
    ) -> Program {
        let program = program.as_ref();
        let mut command = Command::new(program);
        command.args(args).process_group(0);
        environment(&mut command);
        let name = program
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        Program {
            command,
            name,
            input: Vec::new(),
            limit: None,
            together: false,
        }
    }
    pub fn args<A: AsRef<std::ffi::OsStr>>(mut self, args: impl IntoIterator<Item = A>) -> Program {
        self.command.args(args);
        self
    }
    pub fn folder(mut self, folder: &Path) -> Program {
        self.command.current_dir(folder);
        self
    }
    /// What it reads from stdin. Without it, nothing.
    pub fn input(mut self, input: &[u8]) -> Program {
        self.input = input.to_vec();
        self
    }
    /// What it says to stderr goes where its stdout does, in the order in which
    /// it was written, and nothing of it into [`Ending::said`]. For
    /// [`pour`](Program::pour) alone.
    pub fn all_to_stdout(mut self) -> Program {
        self.together = true;
        self
    }
    /// It is ended after that.
    pub fn limit(mut self, limit: Duration) -> Program {
        self.limit = Some(limit);
        self
    }

    fn start(&mut self) -> Done<Child> {
        self.command.stdout(Stdio::piped()).stderr(Stdio::piped());
        self.spawn()
    }

    fn spawn(&mut self) -> Done<Child> {
        self.command.spawn().map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => {
                Fault::new(Kind::Gone, format!("{} isn't installed", self.name))
            }
            _ => Fault::from(e).during(&format!("{} couldn't be started", self.name)),
        })
    }

    /// Runs it to its end, whatever that is, with its stdout into `out`. Faults
    /// are only those of `out`, of starting it, of the time limit and of being
    /// asked to stop.
    pub fn pour(mut self, stop: &Stop, out: Sink) -> Done<Ending> {
        stop.check()?;
        let input = std::mem::take(&mut self.input);
        self.command.stdin(if input.is_empty() {
            Stdio::null()
        } else {
            Stdio::piped()
        });
        let joined = self.together.then(io::pipe).transpose()?;
        let (mut child, stdout) = match joined {
            None => {
                let mut child = self.start()?;
                let stdout = child.stdout.take().map(OwnedFd::from);
                (child, stdout)
            }
            Some((ours, its)) => {
                self.command.stdout(its.try_clone()?).stderr(its);
                let child = self.spawn();
                // It holds its ends until then, and ours would wait for them.
                self.command.stdout(Stdio::null()).stderr(Stdio::null());
                (child?, Some(OwnedFd::from(ours)))
            }
        };
        let stdout = stdout.map(File::from);
        let (stdin, stderr) = (child.stdin.take(), child.stderr.take());
        let mut guard = Guard { child: Some(child) };
        thread::scope(|scope| {
            let feed = scope.spawn(move || {
                // One that ends without reading all of it has its reasons.
                let _ = stdin.map(|mut stdin| stdin.write_all(&input));
            });
            let out =
                scope.spawn(move || stdout.map_or(Ok(()), |mut stdout| pass(&mut stdout, out)));
            let said = scope.spawn(move || stderr.map_or(String::new(), last_of));
            let ended = guard.wait(stop, self.limit, &self.name, &mut || {
                out.is_finished() && said.is_finished()
            });
            let _ = feed.join();
            let (out, said) = (
                out.join().unwrap_or_else(|_| Err(lost())),
                said.join().unwrap_or_default(),
            );
            let status = ended?;
            // A program that says it is broken off says so because of this.
            out?;
            Ok(Ending { status, said })
        })
    }

    /// Runs it to its end and gives what it printed, `most` bytes at most.
    pub fn read(self, stop: &Stop, most: usize) -> Done<(Ending, Vec<u8>)> {
        let mut bucket = Limited {
            data: Vec::new(),
            most,
        };
        let ending = self.pour(stop, &mut bucket)?;
        Ok((ending, bucket.data))
    }

    /// The same for one that has to end well, as text.
    pub fn text(self, stop: &Stop, most: usize) -> Done<String> {
        let name = self.name.clone();
        let (ending, data) = self.read(stop, most)?;
        if !ending.status.success() {
            return Err(Fault::failed(format!("{name}: {}", ending.last_line())));
        }
        Ok(String::from_utf8_lossy(&data).into_owned())
    }

    /// Starts it as something that takes data. What it prints goes into
    /// `onward`, which ends with it. `judge` says what its end means.
    pub fn taking(
        mut self,
        stop: &Stop,
        onward: Option<Box<dyn Out>>,
        judge: fn(&str, &Ending) -> Done,
    ) -> Done<Box<dyn Out>> {
        stop.check()?;
        self.command.stdin(Stdio::piped());
        let mut child = self.start()?;
        let (stdin, stdout, stderr) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take());
        let onward = thread::spawn(move || {
            let mut onward = onward;
            if let Some(mut stdout) = stdout {
                match &mut onward {
                    Some(onward) => pass(&mut stdout, onward)?,
                    None => pass(&mut stdout, &mut io::sink())?,
                }
            }
            Ok(onward)
        });
        let said = thread::spawn(move || stderr.map_or(String::new(), last_of));
        let guard = Guard { child: Some(child) };
        Ok(Box::new(Taking {
            stdin,
            onward: Some(onward),
            said: Some(said),
            guard,
            stop: stop.clone(),
            name: self.name,
            judge,
        }))
    }
}

/// The usual judge: 0 is well, and anything else isn't.
pub fn well(name: &str, ending: &Ending) -> Done {
    if ending.status.success() {
        Ok(())
    } else {
        Err(fault_of(name, ending))
    }
}

fn fault_of(name: &str, ending: &Ending) -> Fault {
    let kind = if ending.said.contains("No space left on device") {
        Kind::Full
    } else {
        Kind::Failed
    };
    Fault::new(kind, format!("{name}: {}", ending.last_line()))
}

fn lost() -> Fault {
    Fault::failed("A thread of this program ended by itself")
}

/// Everything from one to the other, in large pieces.
fn pass(from: &mut impl Read, to: &mut (impl Write + ?Sized)) -> Done {
    let mut piece = vec![0; 64 << 10];
    loop {
        match from.read(&mut piece) {
            Ok(0) => return Ok(()),
            Ok(n) => to.write_all(&piece[..n])?,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
}

/// The end of a text of any length.
fn last_of(mut from: impl Read) -> String {
    let mut end = Vec::new();
    let mut piece = [0; 4 << 10];
    while let Ok(n @ 1..) = from.read(&mut piece) {
        end.extend_from_slice(&piece[..n]);
        if end.len() > 2 * SAID {
            end.drain(..end.len() - SAID);
        }
    }
    String::from_utf8_lossy(&end).into_owned()
}

struct Limited {
    data: Vec<u8>,
    most: usize,
}

impl Write for Limited {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.data.len() + data.len() > self.most {
            return Err(crate::pipe::too_big(self.most as u64).into());
        }
        self.data.extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Whether it ended. Its number stays its own until `Child::wait`, so a signal
/// to its group can't meet a stranger.
fn has_ended(child: &Child) -> Done<bool> {
    let how = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    match waitid(WaitId::Pid(Pid::from_child(child)), how) {
        Ok(ended) => Ok(ended.is_some()),
        Err(rustix::io::Errno::INTR) => Ok(false),
        Err(e) => Err(io::Error::from(e).into()),
    }
}

/// A program that runs, which ends with this at the latest.
struct Guard {
    child: Option<Child>,
}

impl Guard {
    /// Waits for its end, and ends it when it is time. `heard` says whether all
    /// it wrote was read.
    fn wait(
        &mut self,
        stop: &Stop,
        limit: Option<Duration>,
        name: &str,
        heard: &mut dyn FnMut() -> bool,
    ) -> Done<ExitStatus> {
        let began = Instant::now();
        let mut pause = Duration::from_millis(1);
        let mut ended: Option<Instant> = None;
        loop {
            let child = self.child.as_mut().ok_or_else(lost)?;
            if ended.is_none() && has_ended(child)? {
                ended = Some(Instant::now());
            }
            if let Some(since) = ended {
                if heard() {
                    let status = child.wait()?;
                    self.child = None;
                    return Ok(status);
                }
                // What it started may still hold its stdout open.
                if since.elapsed() > GRACE {
                    let _ = kill_process_group(Pid::from_child(child), Signal::KILL);
                }
            } else if stop.is_due() {
                self.end();
                return Err(Fault::stopped());
            } else if limit.is_some_and(|limit| began.elapsed() > limit) {
                self.end();
                return Err(Fault::new(
                    Kind::Slow,
                    format!("{name} took longer than it may"),
                ));
            }
            thread::sleep(pause);
            pause = (pause * 2).min(Duration::from_millis(50));
        }
    }

    /// Asks it and all it started to end, and after a while ends them.
    fn end(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        let group = Pid::from_child(&child);
        let _ = kill_process_group(group, Signal::TERM);
        let asked = Instant::now();
        while asked.elapsed() < GRACE && matches!(has_ended(&child), Ok(false)) {
            thread::sleep(Duration::from_millis(20));
        }
        // Also what it left behind, which would hold the pipes open.
        let _ = kill_process_group(group, Signal::KILL);
        let _ = child.wait();
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.end();
    }
}

type Onward = JoinHandle<Done<Option<Box<dyn Out>>>>;

struct Taking {
    stdin: Option<ChildStdin>,
    onward: Option<Onward>,
    said: Option<JoinHandle<String>>,
    guard: Guard,
    stop: Stop,
    name: String,
    judge: fn(&str, &Ending) -> Done,
}

impl Write for Taking {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.stop.check()?;
        match self.stdin.as_mut().map(|stdin| stdin.write(data)) {
            // It ended early: `finish` says why.
            Some(Err(e)) if e.kind() == io::ErrorKind::BrokenPipe => {
                self.stdin = None;
                Ok(data.len())
            }
            Some(wrote) => wrote,
            None => Ok(data.len()),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Out for Taking {
    fn finish(mut self: Box<Self>) -> Done {
        let whole = self.stdin.take().is_some();
        let (Some(onward), Some(said)) = (self.onward.take(), self.said.take()) else {
            return Err(lost());
        };
        let status = self.guard.wait(&self.stop, None, &self.name, &mut || {
            onward.is_finished() && said.is_finished()
        })?;
        let ending = Ending {
            status,
            said: said.join().unwrap_or_default(),
        };
        let onward = onward.join().unwrap_or_else(|_| Err(lost()));
        // What broke further on comes first: this one broke because of it.
        if let Err(fault) = &onward
            && !fault.is(Kind::Failed)
        {
            return Err(fault.clone());
        }
        (self.judge)(&self.name, &ending)?;
        let onward = onward?;
        if !whole {
            return Err(Fault::failed(format!(
                "{} didn't take all of it",
                self.name
            )));
        }
        onward.map_or(Ok(()), |onward| onward.finish())
    }
}

/// Ends this program and goes on as another, which keeps its number, its
/// terminal and the files that are to stay open. Comes back only if it can't.
pub fn become_program(
    program: &Path,
    args: &[String],
    environment_too: &[(&str, String)],
) -> Fault {
    let mut command = Command::new(program);
    environment(&mut command);
    command
        .args(args)
        .envs(environment_too.iter().map(|(name, value)| (name, value)));
    let path = PathBuf::from(program);
    Fault::from(command.exec()).during(&format!("{} couldn't be started", path.display()))
}
