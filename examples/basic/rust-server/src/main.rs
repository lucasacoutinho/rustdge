mod app;
mod config;
mod domain;
mod health;
mod proto;
mod rpc;
mod server;
mod services;

#[tokio::main]
async fn main() {
    let config = config::Config::from_env();

    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        if let Err(err) = health::check(&config) {
            eprintln!("healthcheck failed: {err}");
            std::process::exit(1);
        }

        return;
    }

    if let Err(err) = server::run(config).await {
        eprintln!("server failed: {err}");
        std::process::exit(1);
    }
}
