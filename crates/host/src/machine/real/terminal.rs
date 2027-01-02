//! The terminal of whoever typed the command, and stdin and stdout.

use crate::{
    fault::{Done, Fault, Kind},
    machine::{Secret, Stop, Terminal},
    pipe::{Out, Sink},
};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    termios::{LocalModes, OptionalActions, Termios, tcgetattr, tcsetattr},
};
use std::{
    fs::{File, OpenOptions},
    io::{self, IsTerminal, Read, Write},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

/// How long somebody has to answer.
const PATIENCE: Duration = Duration::from_secs(300);
/// Of one line. A terminal gives 4,095 at most.
const LONGEST: usize = 10_000;

pub struct RealTerminal {
    pub stop: Stop,
}

/// The terminal itself, whatever stdin and stdout are.
fn tty() -> Option<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .ok()
}

/// Shows again what is typed, when it is dropped.
struct Hidden<'a> {
    tty: &'a File,
    before: Termios,
}

impl Hidden<'_> {
    fn new(tty: &File) -> Done<Hidden<'_>> {
        let before = tcgetattr(tty).map_err(io::Error::from)?;
        let mut hidden = before.clone();
        hidden.local_modes -= LocalModes::ECHO;
        tcsetattr(tty, OptionalActions::Flush, &hidden).map_err(io::Error::from)?;
        Ok(Hidden { tty, before })
    }
}

impl Drop for Hidden<'_> {
    fn drop(&mut self) {
        let _ = tcsetattr(self.tty, OptionalActions::Now, &self.before);
        let mut tty = self.tty;
        let _ = tty.write_all(b"\n");
    }
}

impl RealTerminal {
    /// A line from the terminal. It is waited for in short turns, as a signal
    /// only sets a flag.
    fn line(&self, tty: &File) -> Done<Option<Secret>> {
        let end = Instant::now() + PATIENCE;
        let mut line = Zeroizing::new(Vec::with_capacity(LONGEST));
        loop {
            self.stop.check()?;
            if Instant::now() > end {
                return Ok(None);
            }
            let turn = Timespec {
                tv_sec: 0,
                tv_nsec: 200_000_000,
            };
            match poll(&mut [PollFd::new(tty, PollFlags::IN)], Some(&turn)) {
                Ok(0) | Err(rustix::io::Errno::INTR) => continue,
                Ok(_) => {}
                Err(e) => return Err(io::Error::from(e).into()),
            }
            let mut byte = [0];
            let mut from = tty;
            match from.read(&mut byte)? {
                0 if line.is_empty() => return Ok(None),
                0 => break,
                _ if byte[0] == b'\n' => break,
                _ if line.len() == LONGEST => {
                    return Err(Fault::new(Kind::TooBig, "That line is too long"));
                }
                _ => line.push(byte[0]),
            }
        }
        let text = std::str::from_utf8(&line).map_err(|_| Fault::failed("That isn't text"))?;
        Ok(Some(Secret::new(text.trim().to_string())))
    }
}

impl Terminal for RealTerminal {
    fn say(&self, text: &str, aside: bool) {
        let text = format!("{text}\n");
        let _ = if aside {
            io::stderr().write_all(text.as_bytes())
        } else {
            io::stdout().write_all(text.as_bytes())
        };
    }
    fn show(&self, secret: &Secret) {
        let text = Zeroizing::new(format!("{}\n", **secret));
        let _ = match tty() {
            Some(mut tty) => tty.write_all(text.as_bytes()),
            None => io::stdout().write_all(text.as_bytes()),
        };
    }
    fn is_there(&self) -> bool {
        tty().is_some_and(|tty| tty.is_terminal())
    }
    fn ask(&self, question: &str) -> Done<Option<String>> {
        let Some(mut tty) = tty() else {
            return Ok(None);
        };
        tty.write_all(format!("{} ", crate::output::clean(question)).as_bytes())?;
        Ok(self.line(&tty)?.map(|line| line.to_string()))
    }
    fn ask_secret(&self, question: &str) -> Done<Option<Secret>> {
        let Some(mut tty) = tty() else {
            return Ok(None);
        };
        tty.write_all(format!("{} ", crate::output::clean(question)).as_bytes())?;
        let hidden = Hidden::new(&tty)?;
        let line = self.line(hidden.tty);
        drop(hidden);
        line
    }
    fn input(&self, out: Sink) -> Done<u64> {
        let mut stdin = io::stdin().lock();
        let mut piece = Zeroizing::new(vec![0; 64 << 10]);
        let mut whole = 0;
        loop {
            self.stop.check()?;
            match stdin.read(&mut piece) {
                Ok(0) => return Ok(whole),
                Ok(n) => {
                    out.write_all(&piece[..n])?;
                    whole += n as u64;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
    fn is_screen(&self) -> bool {
        io::IsTerminal::is_terminal(&io::stdout())
    }
    fn output(&self) -> Box<dyn Out> {
        Box::new(Stdout)
    }
}

struct Stdout;

impl Write for Stdout {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        io::stdout().write(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        io::stdout().flush()
    }
}

impl Out for Stdout {
    fn finish(self: Box<Self>) -> Done {
        Ok(io::stdout().flush()?)
    }
}
