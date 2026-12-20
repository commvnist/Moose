//! `comvoipd`: the server. `comvoipd claim-link` prints a fresh link that
//! finishes setting the server up; `comvoipd network-invite` prints the
//! invite to the server network this server keeps (`COMVOIP_NETWORK_SERVERS`);
//! `comvoipd check-config` says whether the settings can work, changing
//! nothing (the installer asks before it applies them);
//! `comvoipd status` says how the server stands (`moose doctor` asks);
//! `comvoipd healthcheck` exits 0 when the running server answers its
//! health check (for container health checks); `comvoipd help` lists these.

use comvoip_server::config::Config;

const USAGE: &str = "\
usage: comvoipd [command]

commands:
  serve           run the server (the default)
  claim-link      print a fresh link that finishes setting the server up
  network-invite  print the invite to this server's network
  check-config    exit 0 when the settings can work; else say which can't
  status          say how the server stands: database, calls, disk, counts
  healthcheck     exit 0 when the server on this machine answers its health check
  help            show this
  version         print the version

Settings are read from COMVOIP_* environment variables: see docs/self-hosting.md.";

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
    // Help and the version need no settings.
    match command.as_deref() {
        Some("help" | "-h" | "--help") => {
            println!("{USAGE}");
            return std::process::ExitCode::SUCCESS;
        }
        Some("version" | "-V" | "--version") => {
            println!("comvoipd {}", env!("CARGO_PKG_VERSION"));
            return std::process::ExitCode::SUCCESS;
        }
        _ => {}
    }
    let config = match Config::from_env() {
        Ok(config) => config,
        Err(e) => {
            eprintln!("comvoipd: {e}");
            return std::process::ExitCode::from(2);
        }
    };
    match command.as_deref() {
        None | Some("serve") => serve(config).await,
        Some("claim-link") => claim_link(&config).await,
        Some("network-invite") => network_invite(&config).await,
        Some("check-config") => check_config(&config),
        Some("status") => {
            if comvoip_server::health::status(&config).await {
                std::process::ExitCode::SUCCESS
            } else {
                std::process::ExitCode::FAILURE
            }
        }
        Some("healthcheck") => healthcheck(&config).await,
        Some(other) => {
            eprintln!("comvoipd: unknown command {other:?}\n\n{USAGE}");
            std::process::ExitCode::from(2)
        }
    }
}

async fn serve(config: Config) -> std::process::ExitCode {
    comvoip_server::open_files::raise_limit();
    let listen = config.listen;
    let started = match comvoip_server::start(config).await {
        Ok(started) => started,
        Err(e) => {
            tracing::error!(error = %e, "could not start");
            return std::process::ExitCode::FAILURE;
        }
    };
    // The link itself stays out of the log: the install command prints a
    // fresh one, which replaces any logged earlier.
    if started.claim_link().is_some() {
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
    match comvoip_server::serve(listener, started.app, stop_signal()).await {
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
    match comvoip_server::media::limits(config.max_file_mb, config.media_max_gb) {
        Ok(_) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("comvoipd: {e}");
            std::process::ExitCode::from(2)
        }
    }
}

async fn claim_link(config: &Config) -> std::process::ExitCode {
    match comvoip_server::new_claim_link(config).await {
        Ok(Some(link)) => {
            println!("{link}");
            std::process::ExitCode::SUCCESS
        }
        Ok(None) => {
            eprintln!("comvoipd: this server is already set up; its owner manages it from the app");
            std::process::ExitCode::from(3)
        }
        Err(e) => {
            eprintln!("comvoipd: could not make a link: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

async fn network_invite(config: &Config) -> std::process::ExitCode {
    match comvoip_server::network::invite(config).await {
        Ok(Some(invite)) => {
            println!("{invite}");
            std::process::ExitCode::SUCCESS
        }
        Ok(None) => {
            eprintln!(
                "comvoipd: this server keeps no network; list the servers to invite in COMVOIP_NETWORK_SERVERS first"
            );
            std::process::ExitCode::from(3)
        }
        Err(e) => {
            eprintln!("comvoipd: could not make the invite: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

/// Asks the server on this machine for /healthz over plain HTTP.
async fn healthcheck(config: &Config) -> std::process::ExitCode {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], config.listen.port()));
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
