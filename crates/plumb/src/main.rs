//! `plumbd`: plumb's review service.

use std::process::ExitCode;

use plumb::config::DeploymentConfig;
use plumb::daemon::Daemon;
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("plumbd: {message}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), String> {
    let path = std::env::var("PLUMB_CONFIG")
        .map_err(|_| "PLUMB_CONFIG names no deployment configuration".to_string())?;
    let text = std::fs::read_to_string(&path).map_err(|e| format!("cannot read {path}: {e}"))?;
    let config = DeploymentConfig::from_toml(&text).map_err(|e| format!("{path}: {e}"))?;
    let listener = TcpListener::bind(&config.server.listen)
        .await
        .map_err(|e| format!("cannot bind {}: {e}", config.server.listen))?;
    let address = listener.local_addr().map_err(|e| e.to_string())?;
    let daemon = Daemon::assemble(config).await.map_err(|e| e.to_string())?;
    println!("plumb listening on http://{address}");
    daemon
        .serve_until(listener, shutdown_signal())
        .await
        .map_err(|e| e.to_string())
}

/// SIGTERM or Ctrl-C: stop taking calls and exit cleanly.
async fn shutdown_signal() {
    let interrupt = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = interrupt => {}
        () = terminate => {}
    }
}
