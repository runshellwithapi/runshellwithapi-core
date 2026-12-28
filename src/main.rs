use std::error::Error;
use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use runshellwithapi::{api, config::Config, systemd::Systemd};
use tracing_subscriber::EnvFilter;

const SYSTEMCTL: &str = "/usr/bin/systemctl";
const SYSTEMCTL_TIMEOUT: Duration = Duration::from_secs(10);
const RESULTS_DIR: &str = "/var/lib/runshellwithapi/results";

#[tokio::main]
async fn main() -> ExitCode {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(std::io::stderr().is_terminal())
        .with_writer(std::io::stderr)
        .init();

    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("runshellwithapi: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), Box<dyn Error>> {
    let config = Config::from_lookup(|name| std::env::var(name).ok())?;
    let address = (config.bind, config.port);
    let systemd = Systemd {
        systemctl: PathBuf::from(SYSTEMCTL),
        timeout: SYSTEMCTL_TIMEOUT,
    };
    let app = api::router(config, systemd, PathBuf::from(RESULTS_DIR));

    let listener = tokio::net::TcpListener::bind(address)
        .await
        .map_err(|e| format!("cannot listen on {}:{}: {e}", address.0, address.1))?;
    tracing::info!("listening on {}", listener.local_addr()?);
    axum::serve(listener, app).await?;
    Ok(())
}
