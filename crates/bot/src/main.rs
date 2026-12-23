//! moose-bot: sets up and runs a Moose bot.

use std::path::PathBuf;
use std::process::ExitCode;

use moose_bot::{Config, Handing, Incoming, Outgoing, State, parse_command, run};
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
}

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
            other => return Err(format!("unknown option {other}")),
        }
    }
    Ok(args)
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = match parse(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(e) => {
            eprintln!("{e}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match go(args).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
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
        "forward-secret" => {
            let state = State::load(&args.state).map_err(|e| e.to_string())?;
            println!("{}", state.forward_secret());
            Ok(())
        }
        "run" => {
            let server = args.server.ok_or("run needs --server <domain>")?;
            if let Some(file) = args.door {
                let link = std::fs::read_to_string(&file)
                    .map_err(|e| format!("{} can't be read: {e}", file.display()))?;
                let mut state = State::load(&args.state).map_err(|e| e.to_string())?;
                state.set_door(&link).map_err(|e| e.to_string())?;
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
                    print(&event.incoming, json);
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

fn print(event: &Incoming, json: bool) {
    if json {
        println!("{}", serde_json::to_string(event).expect("serialises"));
        return;
    }
    match event {
        Incoming::Ready { member: true } => println!("Connected."),
        Incoming::Ready { member: false } => {
            println!("Connected; waiting for an admin to add the bot by its card.")
        }
        Incoming::Message {
            channel_name,
            sender_name,
            text,
            ..
        } => println!("#{channel_name} {sender_name}: {text}"),
        Incoming::Command {
            channel_name,
            sender_name,
            name,
            args,
            ..
        } => println!("#{channel_name} {sender_name} used /{name} {args}"),
        Incoming::Error { message } => eprintln!("{message}"),
    }
}
