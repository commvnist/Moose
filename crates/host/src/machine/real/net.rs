//! The network, by curl, ssh and rsync. A URL goes to curl by stdin, as it may
//! hold a secret, and everybody can read arguments.

use super::program::{Ending, Program};
use crate::{
    fault::{Done, Fault, Kind},
    machine::{Answer, Ask, Certificate, Net, Other, Stop},
    pipe::{Sink, too_big},
    time::Moment,
};
use std::{
    io::{self, Write},
    path::Path,
    time::Duration,
};

pub struct RealNet {
    pub stop: Stop,
}

/// Of an answer's head.
const HEAD: usize = 64 << 10;

/// One line of a file of settings for curl, which has its own marks.
pub(super) fn url_line(url: &str) -> Done<Vec<u8>> {
    if !(url.starts_with("https://") || url.starts_with("http://"))
        || url.contains(char::is_control)
    {
        return Err(Fault::failed("That is no address of a page"));
    }
    Ok(format!(
        "url = \"{}\"\n",
        url.replace('\\', "\\\\").replace('"', "\\\"")
    )
    .into_bytes())
}

/// What curl's number means. Its words may repeat the address, so only those
/// of a download, whose address is no secret, are passed on.
fn judge(ending: &Ending, words: bool) -> Done {
    let kind = match ending.status.code() {
        Some(0) => return Ok(()),
        Some(5..=7) => Kind::Away,
        Some(18 | 28 | 35 | 52 | 55 | 56 | 92) => Kind::Cut,
        Some(22) if ending.said.contains("404") => Kind::Gone,
        Some(51 | 58 | 60 | 77 | 91) => Kind::Refused,
        _ => Kind::Failed,
    };
    let what = match (kind, words) {
        (_, true) => ending.last_line(),
        (Kind::Refused, _) => "Its certificate isn't good".to_string(),
        (Kind::Away | Kind::Cut, _) => "Nobody answers there".to_string(),
        _ => format!("curl ended with {}", ending.status),
    };
    Err(Fault::new(kind, what))
}

/// The head and the body out of what curl printed: the last head, as a proxy
/// or a "100 Continue" may come before it.
pub(super) fn answer_of(data: &[u8]) -> Done<Answer> {
    let damaged = || Fault::damaged("What answers there doesn't speak HTTP");
    let mut rest = data;
    loop {
        let end = rest
            .windows(4)
            .position(|four| four == b"\r\n\r\n")
            .ok_or_else(damaged)?;
        let head = String::from_utf8_lossy(&rest[..end]).into_owned();
        rest = &rest[end + 4..];
        let mut lines = head.split("\r\n");
        let first = lines
            .next()
            .filter(|line| line.starts_with("HTTP/"))
            .ok_or_else(damaged)?;
        let code: u16 = first
            .split(' ')
            .nth(1)
            .and_then(|code| code.parse().ok())
            .ok_or_else(damaged)?;
        if (100..200).contains(&code) {
            continue;
        }
        let header = |line: &str| {
            line.split_once(':')
                .map(|(name, value)| (name.to_ascii_lowercase(), value.trim().to_string()))
        };
        return Ok(Answer {
            code,
            headers: lines.filter_map(header).collect(),
            body: rest.to_vec(),
        });
    }
}

/// Lets so much by and no more: curl before 8.4 keeps to no limit where the
/// other side names no length.
struct AtMost<'a> {
    to: Sink<'a>,
    left: u64,
    most: u64,
}

impl Write for AtMost<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() as u64 > self.left {
            return Err(too_big(self.most).into());
        }
        let took = self.to.write(data)?;
        self.left -= took as u64;
        Ok(took)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.to.flush()
    }
}

/// A machine's name or address, which no program takes for an option.
fn plain(machine: &str) -> Done<&str> {
    let fine = !machine.is_empty()
        && !machine.starts_with('-')
        && machine
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_:@".contains(&b));
    if fine {
        Ok(machine)
    } else {
        Err(Fault::failed("That is no name of a machine"))
    }
}

/// The words rsync starts ssh with. It parts them at spaces itself, so no path
/// may have one.
pub(super) fn ssh_words(to: &Other) -> Done<String> {
    let (key, known) = (to.key.display().to_string(), to.known.display().to_string());
    if [&key, &known]
        .iter()
        .any(|path| path.contains(|c: char| c.is_whitespace() || c == '\'' || c == '"'))
    {
        return Err(Fault::failed(
            "The key's folder has a name that ssh can't take",
        ));
    }
    Ok(format!(
        "ssh -F none -i {key} -p {} -o IdentitiesOnly=yes -o IdentityAgent=none -o BatchMode=yes \
         -o StrictHostKeyChecking=yes -o UserKnownHostsFile={known} -o GlobalKnownHostsFile=/dev/null \
         -o ConnectTimeout=20 -o ServerAliveInterval=30 -o ServerAliveCountMax=4",
        to.port
    ))
}

impl Net for RealNet {
    fn ask(&self, ask: &Ask) -> Done<Answer> {
        let limit = ask.limit.as_secs().max(1).to_string();
        let mut args = vec![
            "-q",
            "-sS",
            "-i",
            "--suppress-connect-headers",
            "--max-time",
            &limit,
            "-K",
            "-",
        ];
        if ask.any_certificate {
            args.push("--insecure");
        }
        let at = ask.at.map(|at| {
            if at.contains(':') {
                format!("[{}]", at.trim_matches(['[', ']']))
            } else {
                at.to_string()
            }
        });
        let at = at.map(|at| format!("::{at}:"));
        args.extend(at.iter().flat_map(|at| ["--connect-to", at.as_str()]));
        let program = Program::new("curl", args)
            .input(&url_line(ask.url)?)
            .limit(ask.limit + Duration::from_secs(10));
        let (ending, data) = program.read(&self.stop, ask.most.saturating_add(HEAD))?;
        judge(&ending, false).map_err(|fault| {
            if fault.is(Kind::Cut) {
                Fault {
                    kind: Kind::Away,
                    ..fault
                }
            } else {
                fault
            }
        })?;
        let answer = answer_of(&data)?;
        if answer.body.len() > ask.most {
            Err(too_big(ask.most as u64))
        } else {
            Ok(answer)
        }
    }
    fn fetch(&self, url: &str, from: u64, most: u64, limit: Duration, out: Sink) -> Done {
        let (limit_text, from_text) = (limit.as_secs().max(1).to_string(), from.to_string());
        let mut args = vec![
            "-q",
            "-fsSL",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "20",
            "--speed-limit",
            "1000",
        ];
        args.extend(["--speed-time", "60", "--max-time", &limit_text, "-K", "-"]);
        if from > 0 {
            args.extend(["-C", &from_text]);
        }
        let program = Program::new("curl", args)
            .input(&url_line(url)?)
            .limit(limit + Duration::from_secs(10));
        judge(
            &program.pour(
                &self.stop,
                &mut AtMost {
                    to: out,
                    left: most,
                    most,
                },
            )?,
            true,
        )
    }
    fn certificate(&self, domain: &str) -> Done<Certificate> {
        let url = url_line(&format!("https://{}/", plain(domain)?))?;
        let args = [
            "-q",
            "-sSvk",
            "-o",
            "/dev/null",
            "--max-time",
            "10",
            "-K",
            "-",
        ];
        let (ending, _) = Program::new("curl", args)
            .input(&url)
            .limit(Duration::from_secs(20))
            .read(&self.stop, 1_000)?;
        let date = |name: &str| {
            let line = ending
                .said
                .lines()
                .filter_map(|line| line.trim_start_matches(['*', ' ']).strip_prefix(name))
                .next();
            line.and_then(|date| Moment::from_certificate(date.trim()))
        };
        match (date("start date:"), date("expire date:")) {
            (Some(from), Some(until)) => Ok(Certificate { from, until }),
            _ => Err(judge(&ending, false)
                .err()
                .unwrap_or_else(|| Fault::failed("It shows no certificate"))),
        }
    }
    fn addresses(&self, name: &str) -> Done<Vec<String>> {
        let (ending, said) = Program::new("getent", ["ahosts", plain(name)?])
            .limit(Duration::from_secs(30))
            .read(&self.stop, 100_000)?;
        // 2: there is no such name.
        if ending.status.code() != Some(2) {
            super::program::well("getent", &ending)?;
        }
        let mut all: Vec<String> = Vec::new();
        for line in String::from_utf8_lossy(&said).lines() {
            let address = line.split_whitespace().next().unwrap_or_default();
            if !address.is_empty() && !all.iter().any(|one| one == address) {
                all.push(address.to_string());
            }
        }
        Ok(all)
    }
    fn own_address(&self) -> Done<Option<String>> {
        // The way to an address outside, which nothing is sent to.
        let (ending, said) = Program::new("ip", ["-4", "route", "get", "192.0.2.1"])
            .limit(Duration::from_secs(30))
            .read(&self.stop, 10_000)?;
        let said = String::from_utf8_lossy(&said).into_owned();
        let mut words = said.split_whitespace();
        let from = words.find(|word| *word == "src").and_then(|_| words.next());
        Ok(from.filter(|_| ending.status.success()).map(str::to_string))
    }
    fn host_key(&self, machine: &str, port: u16) -> Done<String> {
        let port = port.to_string();
        for kind in ["ed25519", "ecdsa", "rsa"] {
            let args = ["-T", "20", "-p", &port, "-t", kind, "--", plain(machine)?];
            let (_, data) = Program::new("ssh-keyscan", args)
                .limit(Duration::from_secs(60))
                .read(&self.stop, 100_000)?;
            let said = String::from_utf8_lossy(&data);
            if let Some(line) = said
                .lines()
                .find(|line| !line.is_empty() && !line.starts_with('#'))
            {
                return Ok(line.to_string());
            }
        }
        Err(Fault::new(
            Kind::Away,
            format!("{machine} doesn't answer to SSH on port {port}"),
        ))
    }
    fn fingerprint(&self, host_key: &str) -> Done<String> {
        let program =
            Program::new("ssh-keygen", ["-l", "-f", "-"]).input(format!("{host_key}\n").as_bytes());
        let said = program
            .limit(Duration::from_secs(20))
            .text(&self.stop, 10_000)?;
        let print = said
            .split(' ')
            .nth(1)
            .filter(|print| print.starts_with("SHA256:"));
        print
            .map(str::to_string)
            .ok_or_else(|| Fault::damaged("That is no key of a machine"))
    }
    fn new_login(&self, path: &Path) -> Done {
        let args = ["-q", "-t", "ed25519", "-N", "", "-C", "moose-backups", "-f"];
        Program::new("ssh-keygen", args)
            .args([path.as_os_str()])
            .limit(Duration::from_secs(20))
            .text(&self.stop, 10_000)
            .map(drop)
    }
    fn copy(&self, folder: &Path, only: &[&str], to: &Other) -> Done {
        let (ssh, there) = (ssh_words(to)?, format!("{}:x", plain(&to.who)?));
        let only: Vec<String> = only.iter().map(|name| format!("./{name}")).collect();
        let program = Program::new(
            "rsync",
            ["-rt", "--ignore-existing", "--timeout=600", "-e", &ssh],
        )
        .args(["--"]);
        let ending = program
            .args(only)
            .args([&there])
            .folder(folder)
            .pour(&self.stop, &mut io::sink())?;
        if ending.status.success() {
            return Ok(());
        }
        let has = |words: &[&str]| words.iter().any(|word| ending.said.contains(word));
        let kind = if has(&[
            "Permission denied",
            "verification failed",
            "IDENTIFICATION HAS CHANGED",
        ]) {
            Kind::Refused
        } else if has(&["No space left", "quota exceeded"]) {
            Kind::Full
        } else if matches!(ending.status.code(), Some(255 | 10 | 12 | 30 | 35)) {
            Kind::Away
        } else {
            Kind::Failed
        };
        // rsync's own last line says only that there was an error before it.
        let line = ending
            .said
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty() && !line.starts_with("rsync error"));
        Err(Fault::new(
            kind,
            line.map_or_else(|| ending.last_line(), str::to_string),
        ))
    }
}
