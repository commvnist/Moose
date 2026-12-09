use comvoip_server::config::Config;

#[tokio::main]
async fn main() -> std::process::ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,sqlx=warn".into()),
        )
        .init();
    let config = match Config::from_env() {
        Ok(config) => config,
        Err(e) => {
            eprintln!("comvoipd: {e}");
            return std::process::ExitCode::from(2);
        }
    };
    let listen = config.listen;
    let started = match comvoip_server::start(config).await {
        Ok(started) => started,
        Err(e) => {
            tracing::error!(error = %e, "could not start");
            return std::process::ExitCode::FAILURE;
        }
    };
    if let Some(link) = started.claim_link() {
        // The install script shows this line to whoever installed the server.
        tracing::info!(claim_link = %link, "Finish setting up your server: open {link}");
    }
    let listener = match tokio::net::TcpListener::bind(listen).await {
        Ok(listener) => listener,
        Err(e) => {
            tracing::error!(error = %e, %listen, "could not listen");
            return std::process::ExitCode::FAILURE;
        }
    };
    tracing::info!(%listen, "serving");
    let shutdown = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    match comvoip_server::serve(listener, started.app, shutdown).await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!(error = %e, "server stopped");
            std::process::ExitCode::FAILURE
        }
    }
}
