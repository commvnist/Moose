//! moose-bot: sets up and runs a Moose bot.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use moose_bot::{
    Config, Handing, Incoming, Outgoing, State, parse_command, post, run, sender_in_words,
};
use tokio::io::AsyncBufReadExt;
use tokio::sync::mpsc;

const USAGE: &str = "\
Usage:
  moose-bot init --name <name> [--state <dir>]
      Makes the bot's keys in <dir> (default ./moose-bot), kept there only.
  moose-bot card [--command \"name: description\"]... [--state <dir>]
      Prints the code an admin pastes in Community settings > Bots to add
      the bot. Each --command is listed for members to use as /name.
  moose-bot run --server <domain[:port]> [--forward <url>] [--json] [--door <file>] [--state <dir>]
      Connects and prints each message and command in the bot's channels.
      --forward POSTs each as JSON to <url>, signed with the header
      X-Moose-Signature: sha256=<hex HMAC-SHA256 of the body>.
      --json prints one JSON object per line, and reads lines such as
      {\"op\":\"send\",\"channel\":12,\"text\":\"hello\"} to send.
      --gateway <url> connects to that WebSocket URL instead of
      wss://<server>/v1/gateway (for a test server).
      --door <file>, for a private server: the file holds the link its owner
      gave, https://<server>/<...>/, which other programs' lists of what
      runs would show here. Needed once; the bot keeps it in <dir>.
  moose-bot post --server <domain[:port]> --channel <name or id> [--file <path>] [--timeout <seconds>]
                 [--door <file>] [--state <dir>] [<text>]
      Posts one message and ends: <text>, or what the file holds, or else
      what comes on standard input. Ends with 0 once the server has taken
      it, and otherwise says why on standard error. Gives up after
      --timeout seconds (60). --gateway works as for run.
  moose-bot forward-secret [--state <dir>]
      Prints, as hex, the 32-byte key --forward signs with, for the
      receiving end: decode the hex and key the HMAC with those bytes.
";

struct Args {
    command: String,
    state: PathBuf,
    name: Option<String>,
    commands: Vec<String>,
    server: Option<String>,
    gateway: Option<String>,
    forward: Option<String>,
    door: Option<PathBuf>,
    json: bool,
    channel: Option<String>,
    file: Option<PathBuf>,
    timeout: Option<u64>,
    text: Option<String>,
}

/// The most read of a file or standard input: far past what a message holds.
const READ_MOST: u64 = 1 << 20;

fn parse(mut raw: impl Iterator<Item = String>) -> Result<Args, String> {
    let command = raw.next().ok_or("say which command")?;
    let mut args = Args {
        command,
        state: PathBuf::from("moose-bot"),
        name: None,
        commands: vec![],
        server: None,
        gateway: None,
        forward: None,
        door: None,
        json: false,
        channel: None,
        file: None,
        timeout: None,
        text: None,
    };
    while let Some(flag) = raw.next() {
        let mut value = || raw.next().ok_or(format!("{flag} needs a value"));
        match flag.as_str() {
            "--state" => args.state = PathBuf::from(value()?),
            "--name" => args.name = Some(value()?),
            "--command" => args.commands.push(value()?),
            "--server" => args.server = Some(value()?),
            "--gateway" => args.gateway = Some(value()?),
            "--forward" => args.forward = Some(value()?),
            "--door" => args.door = Some(PathBuf::from(value()?)),
            "--json" => args.json = true,
            "--channel" => args.channel = Some(value()?),
            "--file" => args.file = Some(PathBuf::from(value()?)),
            "--timeout" => {
                let seconds = value()?.parse().ok().filter(|s| (1..=86_400).contains(s));
                args.timeout = Some(seconds.ok_or("--timeout takes seconds, 1 to 86400")?);
            }
            text if args.command == "post" && !text.starts_with("--") => {
                if args.text.replace(text.to_owned()).is_some() {
                    return Err("post takes the text as one argument: quote it".into());
                }
            }
            other => return Err(format!("unknown option {other}")),
        }
    }
    Ok(args)
}

#[tokio::main]
async fn main() {
    let code = match parse(std::env::args().skip(1)) {
        Ok(args) => match go(args).await {
            Ok(()) => 0,
            Err(e) => {
                let _ = writeln!(std::io::stderr(), "{e}");
                1
            }
        },
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "{e}\n\n{USAGE}");
            2
        }
    };
    end(code)
}

/// Ends the process also while standard input is held open: a read of it
/// can't be broken off, and returning from `main` would wait for it.
fn end(code: i32) -> ! {
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    std::process::exit(code)
}

async fn go(args: Args) -> Result<(), String> {
    match args.command.as_str() {
        "init" => {
            let name = args.name.ok_or("init needs --name <name>")?;
            let state = State::init(&args.state, &name).map_err(|e| e.to_string())?;
            println!(
                "Made the bot {} in {}. Its keys stay there: back the folder up, and share it with no one.\nNext: `moose-bot card` prints the code an admin uses to add it.",
                state.name(),
                args.state.display()
            );
            Ok(())
        }
        "card" => {
            let mut state = State::load(&args.state).map_err(|e| e.to_string())?;
            if !args.commands.is_empty() {
                let commands = args
                    .commands
                    .iter()
                    .map(|c| parse_command(c))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| e.to_string())?;
                state.set_commands(commands).map_err(|e| e.to_string())?;
            }
            println!("{}", state.card());
            Ok(())
        }
        "post" => {
            let server = args.server.ok_or("post needs --server <domain>")?;
            let channel = args.channel.ok_or("post needs --channel <name or id>")?;
            let text = match (args.text, args.file) {
                (Some(_), Some(_)) => return Err("give post a text or --file, not both".into()),
                (Some(text), None) => text,
                (None, Some(file)) => std::fs::File::open(&file)
                    .and_then(read_text)
                    .map_err(|e| format!("{} can't be read: {e}", file.display()))?,
                (None, None) => read_text(std::io::stdin())
                    .map_err(|e| format!("Standard input can't be read: {e}"))?,
            };
            if let Some(file) = args.door {
                keep_door(&args.state, &file)?;
            }
            let config = Config {
                server,
                gateway: args.gateway,
                forward: None,
            };
            let within = Duration::from_secs(args.timeout.unwrap_or(60));
            post(&args.state, config, &channel, &text, within)
                .await
                .map_err(|e| e.to_string())
        }
        "forward-secret" => {
            let state = State::load(&args.state).map_err(|e| e.to_string())?;
            println!("{}", state.forward_secret());
            Ok(())
        }
        "run" => {
            let server = args.server.ok_or("run needs --server <domain>")?;
            if let Some(file) = args.door {
                keep_door(&args.state, &file)?;
            }
            let config = Config {
                server,
                gateway: args.gateway,
                forward: args.forward,
            };
            let (incoming_tx, mut incoming) = mpsc::unbounded_channel();
            let (outgoing, outgoing_rx) = mpsc::unbounded_channel();
            let json = args.json;
            if json {
                // Weak, so the printer ends with the run.
                tokio::spawn(read_sends(outgoing, incoming_tx.downgrade()));
            } else {
                // Held, so the run lasts until the process is stopped.
                std::mem::forget(outgoing);
            }
            let printer = tokio::spawn(async move {
                while let Some(event) = incoming.recv().await {
                    if let Err(e) = print(&event.incoming, json) {
                        // Whoever read it is gone. What wasn't printed comes
                        // again at the next start.
                        let _ = writeln!(std::io::stderr(), "The output can't be written ({e}).");
                        end(1)
                    }
                    event.done();
                }
            });
            let ran = run(&args.state, config, incoming_tx, outgoing_rx).await;
            // The last events are printed before exiting.
            let _ = printer.await;
            ran.map_err(|e| e.to_string())
        }
        other => Err(format!("unknown command {other}\n\n{USAGE}")),
    }
}

fn keep_door(state: &Path, file: &Path) -> Result<(), String> {
    let link = std::fs::read_to_string(file)
        .map_err(|e| format!("{} can't be read: {e}", file.display()))?;
    let mut state = State::load(state).map_err(|e| e.to_string())?;
    state.set_door(&link).map_err(|e| e.to_string())
}

/// The text of `from`, which must be UTF-8.
fn read_text(from: impl std::io::Read) -> std::io::Result<String> {
    let mut text = String::new();
    from.take(READ_MOST + 1).read_to_string(&mut text)?;
    if text.len() as u64 > READ_MOST {
        return Err(std::io::Error::other("it is too long for a message"));
    }
    Ok(text)
}

/// Reads JSON lines from stdin, each an [`Outgoing`]; ends the run at end
/// of input.
async fn read_sends(
    outgoing: mpsc::UnboundedSender<Outgoing>,
    incoming: mpsc::WeakUnboundedSender<Handing>,
) {
    let mut lines = tokio::io::BufReader::new(tokio::io::stdin()).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<Outgoing>(&line) {
            Ok(op) => {
                if outgoing.send(op).is_err() {
                    return;
                }
            }
            Err(e) => {
                if let Some(incoming) = incoming.upgrade() {
                    let _ = incoming.send(
                        Incoming::Error {
                            message: format!("A line isn't an operation ({e}): {line}"),
                        }
                        .into(),
                    );
                }
            }
        }
    }
}

fn print(event: &Incoming, json: bool) -> std::io::Result<()> {
    let mut out = std::io::stdout();
    if json {
        let line = serde_json::to_string(event).expect("serialises");
        return writeln!(out, "{line}");
    }
    match event {
        Incoming::Error { message } => writeln!(std::io::stderr(), "{message}"),
        event => writeln!(out, "{}", plain(event)),
    }
}

/// What a person reads of `event`.
fn plain(event: &Incoming) -> String {
    match event {
        Incoming::Ready { member: true } => "Connected.".into(),
        Incoming::Ready { member: false } => {
            "Connected; waiting for an admin to add the bot by its card.".into()
        }
        Incoming::Message {
            channel_name,
            sender_name,
            sender_doubt,
            text,
            webhook,
            webhook_gone,
            ..
        } => {
            let of = match (webhook, webhook_gone) {
                (Some(_), _) => " (relaying a webhook)",
                (None, true) => " (relaying a removed webhook)",
                (None, false) => "",
            };
            let from = sender_in_words(sender_name, *sender_doubt);
            format!("#{channel_name} {from}{of}: {text}")
        }
        Incoming::Command {
            channel_name,
            sender_name,
            sender_doubt,
            name,
            args,
            ..
        } => {
            let from = sender_in_words(sender_name, *sender_doubt);
            format!("#{channel_name} {from} used /{name} {args}")
        }
        Incoming::Error { message } => message.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use moose_bot::SenderDoubt;

    #[test]
    fn a_webhooks_post_is_not_printed_as_the_members_own_words() {
        let line = |webhook, webhook_gone, sender_doubt| {
            plain(&Incoming::Message {
                channel: 1,
                channel_name: "general".into(),
                id: 1,
                sender: String::new(),
                sender_name: "Ann".into(),
                sender_doubt,
                text: "hello".into(),
                bot: false,
                webhook,
                webhook_gone,
            })
        };
        assert_eq!(line(None, false, None), "#general Ann: hello");
        assert_eq!(
            line(None, false, Some(SenderDoubt::NotConfirmed)),
            "#general Ann (not confirmed yet): hello"
        );
        assert_eq!(
            line(Some(3), false, None),
            "#general Ann (relaying a webhook): hello"
        );
        assert_eq!(
            line(None, true, None),
            "#general Ann (relaying a removed webhook): hello"
        );
    }
}
