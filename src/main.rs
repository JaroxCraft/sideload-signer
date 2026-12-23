//! Starts the service: reads the settings, starts the signer and serves the pages.

use std::net::SocketAddr;
use std::process::ExitCode;

use sideload_signer::config::Settings;
use sideload_signer::services::Services;
use sideload_signer::{VERSION, logging, web};

fn variable(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

/// The development server is only part of debug builds.
fn development() -> bool {
    cfg!(debug_assertions)
}

fn start() -> Result<(), String> {
    let port: u16 = match variable("PORT") {
        Some(port) => port.parse().map_err(|_| format!("PORT must be a port number, got {port:?}"))?,
        None => 8000,
    };
    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        return check_health(port);
    }
    let local = format!("http://127.0.0.1:{}", variable("DEV_PORT").unwrap_or_else(|| port.to_string()));
    let settings = Settings::load(std::env::vars(), development().then_some(local.as_str()))?;
    logging::setup(settings.log_level, settings.log_json);
    let services = Services::build(settings)?;
    services.runner.start();

    let host: std::net::IpAddr = match variable("HOST") {
        Some(host) => host.parse().map_err(|_| format!("HOST must be an address, got {host:?}"))?,
        None => std::net::Ipv4Addr::UNSPECIFIED.into(),
    };
    let runtime = tokio::runtime::Runtime::new().map_err(|error| error.to_string())?;
    runtime.block_on(async {
        let site = web::app(services, development()).map_err(|error| error.to_string())?;
        let address = SocketAddr::new(host, port);
        let listener = tokio::net::TcpListener::bind(address)
            .await
            .map_err(|error| format!("Cannot listen on {address}: {error}"))?;
        log::info!("Sideload Signer {VERSION} listens on {address}");
        axum::serve(listener, site.into_make_service_with_connect_info::<SocketAddr>())
            .with_graceful_shutdown(stop_requested())
            .await
            .map_err(|error| error.to_string())
    })?;
    // A job that is still running is reported as interrupted at the next start.
    runtime.shutdown_background();
    Ok(())
}

async fn stop_requested() {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signals can be received");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate.recv() => {}
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
    // Open pages keep a request waiting; do not wait for those.
    tokio::spawn(async {
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        std::process::exit(0);
    });
}

/// `sideload-signer healthcheck`, so the image needs no other program for it.
fn check_health(port: u16) -> Result<(), String> {
    let answer = ureq::get(format!("http://127.0.0.1:{port}/healthz")).call();
    answer.map(drop).map_err(|error| error.to_string())
}

fn main() -> ExitCode {
    match start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("Configuration error: {message}");
            ExitCode::from(2)
        }
    }
}
