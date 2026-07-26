mod app;
mod config;
mod domain;
mod health;
mod proto;
mod rpc;
mod server;
mod services;

use std::process::ExitCode;
use std::time::Duration;

const BLOCKING_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

fn main() -> ExitCode {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("failed to build Tokio runtime");
    let exit_code = runtime.block_on(run());
    runtime.shutdown_timeout(BLOCKING_SHUTDOWN_TIMEOUT);
    exit_code
}

async fn run() -> ExitCode {
    let config = config::Config::from_env();

    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        if let Err(err) = health::check(&config) {
            eprintln!("healthcheck failed: {err}");
            return ExitCode::FAILURE;
        }

        return ExitCode::SUCCESS;
    }

    if let Err(err) = server::run(config).await {
        eprintln!("server failed: {err}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}
