//! `moosed`: the server. `moosed claim-link` prints a fresh link that
//! finishes setting the server up;
//! `moosed check-config` says whether the settings can work, changing
//! nothing (moose-host asks before it applies them);
//! `moosed accounts` lists, suspends and deletes the accounts at home here;
//! `moosed private-check` says who and what wouldn't get in through this
//! server's door (`moose private` asks);
//! `moosed status` says how the server stands (`moose doctor` asks);
//! `moosed in-call` exits 0 while somebody is in a call (an update at night
//! asks);
//! `moosed front` shares port 443 between the web server and the call server
//! (`MOOSE_CALLS_ON_443`), and `moosed front check` exits 0 while it runs;
//! `moosed notice` sends the owner's own address a test (`moose notice` asks);
//! `moosed after-restore` readies a database that a backup was loaded into
//! (`moose restore` asks);
//! `moosed where-to` prints what this server is to say once it is closed, where
//! its owner named another address, and `moosed closed` says that and nothing
//! else (`moose export` asks for both);
//! `moosed healthcheck` exits 0 when the running server answers its
//! health check (for container health checks); `moosed help` lists these.

use moose_server::config::Config;
use moose_server::db;

const USAGE: &str = "\
usage: moosed [command]

commands:
  serve           run the server (the default)
  claim-link      print a fresh link that finishes setting the server up
  check-config    exit 0 when the settings can work; else say which can't
  accounts        list the accounts here; with suspend, resume or delete and
                  a name, do that to one
  status          say how the server stands: database, calls, disk, counts
  in-call         exit 0 while somebody is in a call, 1 while nobody is, and
                  2 when the call server can't be asked
  private-check   say how many devices, members and invites wouldn't get in
                  if only the server's door led here
  front           take connections for the web server and calls on one port;
                  with check, exit 0 while that runs
  notice          send a test to the address in MOOSE_NOTICE_URL
  after-restore   ready the database named after it, which a backup was loaded
                  into, to take this server's place; then the Unix time at
                  which the backup was made. Says what it lacks. With
                  \"renamed\" last, the server goes on under MOOSE_DOMAIN
  where-to        print what this server answers once it is closed, where its
                  owner named another address; nothing where they didn't
  closed          answer only that, from the file named after it; with check,
                  exit 0 while that runs
  healthcheck     exit 0 when the server on this machine answers its health check
  help            show this
  version         print the version

Settings are read from MOOSE_* environment variables: see docs/self-hosting.md.";

#[tokio::main]
async fn main() -> std::process::ExitCode {
    tracing_subscriber::fmt()
        // Colours only at a terminal: in a log they are unreadable codes.
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stdout()))
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,sqlx=warn".into()),
        )
        .init();
    let command = std::env::args().nth(1);
    // Help, the version, the front and a closed server need no settings.
    match command.as_deref() {
        Some("help" | "-h" | "--help") => {
            println!("{USAGE}");
            return std::process::ExitCode::SUCCESS;
        }
        Some("version" | "-V" | "--version") => {
            println!("moosed {}", env!("CARGO_PKG_VERSION"));
            return std::process::ExitCode::SUCCESS;
        }
        Some("front") => return front(std::env::args().skip(2).collect()).await,
        Some("closed") => return closed(std::env::args().skip(2).collect()).await,
        _ => {}
    }
    let config = match Config::from_env() {
        Ok(config) => config,
        Err(e) => {
            eprintln!("moosed: {e}");
            return std::process::ExitCode::from(2);
        }
    };
    match command.as_deref() {
        None | Some("serve") => serve(config).await,
        Some("claim-link") => claim_link(&config).await,
        Some("check-config") => check_config(&config),
        Some("status") => {
            // For `moose doctor`, which reads the lines whatever they say.
            let print = std::env::args().nth(2).is_some_and(|arg| arg == "--print");
            if moose_server::health::status(&config).await || print {
                std::process::ExitCode::SUCCESS
            } else {
                std::process::ExitCode::FAILURE
            }
        }
        Some("private-check") => private_check(&config).await,
        Some("accounts") => accounts(&config).await,
        Some("notice") => notice(&config).await,
        Some("after-restore") => after_restore(&config).await,
        Some("where-to") => where_to(&config).await,
        Some("healthcheck") => healthcheck(config.listen.port()).await,
        Some("in-call") => in_call(&config).await,
        Some(other) => {
            eprintln!("moosed: unknown command {other:?}\n\n{USAGE}");
            std::process::ExitCode::from(2)
        }
    }
}

async fn serve(config: Config) -> std::process::ExitCode {
    moose_server::upkeep::end_with_a_lost_lock();
    moose_server::open_files::raise_limit();
    let listen = config.listen;
    // Before the database is changed: one that serves it may be older.
    let only = match db::Only::take(&config.database_url, db::WAIT).await {
        Ok(only) => only,
        Err(e) => {
            tracing::error!(error = %e, "could not start");
            return std::process::ExitCode::FAILURE;
        }
    };
    let started = match moose_server::start(config).await {
        Ok(started) => started,
        Err(e) => {
            tracing::error!(error = %e, "could not start");
            return std::process::ExitCode::FAILURE;
        }
    };
    // The link itself stays out of the log: the install command prints a
    // fresh one, which replaces any made earlier.
    if !started.app.community.is_founded().await {
        tracing::info!("Not set up yet: run the install command again for a setup link");
    }
    let listener = match tokio::net::TcpListener::bind(listen).await {
        Ok(listener) => listener,
        Err(e) => {
            tracing::error!(error = %e, %listen, "could not listen");
            return std::process::ExitCode::FAILURE;
        }
    };
    tracing::info!(%listen, "serving");
    let lost = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let shutdown = {
        let lost = lost.clone();
        async move {
            tokio::select! {
                () = stop_signal() => {}
                () = only.lost(db::LOOKED_EVERY) => {
                    tracing::error!("another moosed serves this database now; stopping");
                    lost.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
        }
    };
    match moose_server::serve(listener, started.app, shutdown).await {
        Ok(()) if lost.load(std::sync::atomic::Ordering::Relaxed) => {
            std::process::ExitCode::FAILURE
        }
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!(error = %e, "server stopped");
            std::process::ExitCode::FAILURE
        }
    }
}

async fn front(args: Vec<String>) -> std::process::ExitCode {
    use moose_server::front;
    let args: Vec<&'static str> = args.into_iter().map(|a| &*a.leak()).collect();
    let done = match (&args[..], args.first().map(|p| p.parse())) {
        ([], _) => front::run(stop_signal()).await,
        (["check"], _) if front::runs().await => Ok(()),
        (["check"], _) => return std::process::ExitCode::FAILURE,
        // The browser tests', which have no container to give each its name.
        ([_, web, calls], Some(Ok(port))) => front::run_at(port, web, calls, stop_signal()).await,
        _ => {
            eprintln!(
                "moosed: unknown command \"front {}\"\n\n{USAGE}",
                args.join(" ")
            );
            return std::process::ExitCode::from(2);
        }
    };
    match done {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!(error = %e, "could not listen");
            std::process::ExitCode::FAILURE
        }
    }
}

/// Prints what the closed server is to answer, in base64url, or nothing.
async fn where_to(config: &Config) -> std::process::ExitCode {
    use base64::Engine as _;
    use moose_proto::Message as _;
    match moose_server::moved::where_to(config).await {
        Ok(moved) => {
            if let Some(moved) = moved {
                let text = base64::engine::general_purpose::URL_SAFE_NO_PAD;
                println!("moved {}", text.encode(moved.encode_to_vec()));
            }
            std::process::ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("moosed: where this server goes couldn't be told: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

/// Where the server, and a closed one, listens in its container.
const PORT: u16 = 8080;

/// `moosed closed <file>`: serves what [`where_to`] printed into the file, until
/// it is stopped.
async fn closed(args: Vec<String>) -> std::process::ExitCode {
    use base64::Engine as _;
    let (file, port) = match &args[..] {
        [check] if check == "check" => return healthcheck(PORT).await,
        [file] => (file, PORT),
        // A test's.
        [file, port] if port.parse::<u16>().is_ok() => (file, port.parse().unwrap_or(PORT)),
        _ => {
            eprintln!("usage: moosed closed <file>");
            return std::process::ExitCode::from(2);
        }
    };
    let text = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let moved = match std::fs::read_to_string(file).map(|said| text.decode(said.trim())) {
        Ok(Ok(moved)) if !moved.is_empty() => moved,
        _ => {
            eprintln!("moosed: {file} doesn't say where this server went");
            return std::process::ExitCode::FAILURE;
        }
    };
    let web = std::env::var("MOOSE_WEB_DIR").unwrap_or_else(|_| "/usr/share/moose/web".into());
    let https = port == PORT;
    let routes = moose_server::moved::closed(moved, web.as_ref(), https);
    let listener = match tokio::net::TcpListener::bind(("0.0.0.0", port)).await {
        Ok(listener) => listener,
        Err(e) => {
            tracing::error!(error = %e, port, "could not listen");
            return std::process::ExitCode::FAILURE;
        }
    };
    tracing::info!(port, "closed; saying where this server went");
    let served = axum::serve(listener, routes).with_graceful_shutdown(stop_signal());
    match served.await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!(error = %e, "server stopped");
            std::process::ExitCode::FAILURE
        }
    }
}

/// Ctrl-C, or SIGTERM, which container runtimes send to stop a service.
async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = term.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
    tracing::info!("stopping");
}

/// Each setting read by itself by now, this asks whether they work together.
fn check_config(config: &Config) -> std::process::ExitCode {
    match moose_server::media::limits(config.max_file_mb, config.media_max_gb) {
        Ok(_) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("moosed: {e}");
            std::process::ExitCode::from(2)
        }
    }
}

async fn private_check(config: &Config) -> std::process::ExitCode {
    match moose_server::doors::check(config).await {
        Ok(lines) => {
            println!("{}", lines.join("\n"));
            std::process::ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("moosed: who would be shut out couldn't be told: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

/// Sends a test to the owner's address for what goes wrong.
async fn notice(config: &Config) -> std::process::ExitCode {
    match moose_server::trouble::test(config).await {
        Some(Ok(())) => std::process::ExitCode::SUCCESS,
        Some(Err(why)) => {
            eprintln!("moosed: the notice didn't get there: {why}");
            std::process::ExitCode::FAILURE
        }
        None => {
            eprintln!("moosed: no address is set");
            std::process::ExitCode::from(3)
        }
    }
}

/// `moosed after-restore <database> [<made>] [renamed]`. Prints what the one in use holds
/// and the restored one doesn't: a count for each kind, and each file by name.
async fn after_restore(config: &Config) -> std::process::ExitCode {
    let mut args: Vec<String> = std::env::args().skip(2).collect();
    let renamed = args
        .pop_if(|last| last == "renamed")
        .map(|_| &config.domain);
    let (beside, made) = match &args[..] {
        [beside] => (beside, None),
        [beside, made] if made.parse::<i64>().is_ok() => (beside, made.parse().ok()),
        _ => {
            eprintln!(
                "usage: moosed after-restore <database> [<when the backup was made>] [renamed]"
            );
            return std::process::ExitCode::from(2);
        }
    };
    match db::restored::ready(&config.database_url, beside, made, renamed).await {
        Ok(lost) => {
            println!("messages {}", lost.messages);
            println!("accounts {}", lost.accounts);
            println!("changes {}", lost.changes);
            println!("devices {}", lost.devices);
            for file in lost.files {
                println!("file {file}");
            }
            std::process::ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("moosed: the restored database couldn't be readied: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

async fn claim_link(config: &Config) -> std::process::ExitCode {
    match moose_server::new_claim_link(config).await {
        Ok(Some(link)) => {
            println!("{link}");
            std::process::ExitCode::SUCCESS
        }
        Ok(None) => {
            eprintln!("moosed: this server is already set up; its owner manages it from the app");
            std::process::ExitCode::from(3)
        }
        Err(e) => {
            eprintln!("moosed: could not make a link: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

/// `moosed accounts`: lists the accounts here, or with `suspend`,
/// `resume` or `delete` and a name changes one. Asks nothing: moose-host
/// does before it deletes.
async fn accounts(config: &Config) -> std::process::ExitCode {
    use moose_server::operator;
    use std::process::ExitCode;
    let mut args = std::env::args().skip(2);
    let (what, name, option) = (args.next(), args.next(), args.next());
    let pool = match moose_server::db::open(config).await {
        Ok(pool) => pool,
        Err(e) => {
            eprintln!("moosed: the database can't be reached: {e}");
            return ExitCode::FAILURE;
        }
    };
    let name = name.map(|n| n.to_ascii_lowercase());
    let changed = match (what.as_deref(), &name, option.as_deref()) {
        (None | Some("list"), None, None) => match operator::list(&pool).await {
            Ok(accounts) => {
                println!(
                    "{:<32} {:<10} {:<10} {:>8}  state",
                    "name", "made", "last used", "sign-ins"
                );
                for a in accounts {
                    let state = match a.suspended {
                        Some(day) => format!("suspended {day}"),
                        None => "active".into(),
                    };
                    println!(
                        "{:<32} {:<10} {:<10} {:>8}  {state}",
                        a.name,
                        a.made,
                        a.used.as_deref().unwrap_or("-"),
                        a.sign_ins
                    );
                }
                return ExitCode::SUCCESS;
            }
            Err(e) => Err(e.into()),
        },
        (Some("suspend"), Some(name), None) => operator::suspend(&pool, name).await,
        (Some("resume"), Some(name), None) => operator::resume(&pool, name).await,
        (Some("delete"), Some(name), option @ (None | Some("--owner"))) => {
            operator::delete(&pool, &config.domain, name, option.is_some()).await
        }
        _ => {
            eprintln!(
                "usage: moosed accounts [list | suspend <name> | resume <name> | delete <name> [--owner]]"
            );
            return ExitCode::from(2);
        }
    };
    match changed {
        Ok(()) => ExitCode::SUCCESS,
        Err(e @ operator::Refusal::Unknown(_)) => {
            eprintln!("moosed: {e}");
            ExitCode::from(3)
        }
        Err(e @ operator::Refusal::Owner(_)) => {
            eprintln!("moosed: {e}; delete it anyway with --owner");
            ExitCode::from(4)
        }
        Err(e) => {
            eprintln!("moosed: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Asks the server on this machine for /healthz over plain HTTP.
async fn in_call(config: &Config) -> std::process::ExitCode {
    let calls = moose_server::calls::Calls::new(config.livekit.clone());
    // Without a call server there is no call to be in.
    if !calls.available() {
        return std::process::ExitCode::FAILURE;
    }
    match calls.somebody_in_a_call().await {
        Ok(true) => std::process::ExitCode::SUCCESS,
        Ok(false) => std::process::ExitCode::FAILURE,
        Err(e) => {
            eprintln!("moosed: {e}");
            std::process::ExitCode::from(2)
        }
    }
}

async fn healthcheck(port: u16) -> std::process::ExitCode {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let check = async {
        let mut stream = tokio::net::TcpStream::connect(addr).await.ok()?;
        stream
            .write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await
            .ok()?;
        let mut head = [0u8; 12];
        stream.read_exact(&mut head).await.ok()?;
        Some(head.starts_with(b"HTTP/1.1 200"))
    };
    match tokio::time::timeout(std::time::Duration::from_secs(5), check).await {
        Ok(Some(true)) => std::process::ExitCode::SUCCESS,
        _ => std::process::ExitCode::FAILURE,
    }
}
