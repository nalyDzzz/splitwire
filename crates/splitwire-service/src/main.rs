//! The privileged half of Splitwire.
//!
//! Runs as a Windows service (LocalSystem) or a systemd service (root) so the
//! desktop app never needs admin rights. It listens on a named pipe or Unix
//! socket, and on request starts sing-box with a config it generates itself
//! from the tunnel it was sent.
//!
//! ```text
//! splitwire-service run         run in this console (needs an elevated terminal);
//!                               also what the systemd unit runs
//! splitwire-service install     install (on Linux, enable) and start the service
//! splitwire-service uninstall   stop and remove (on Linux, disable) the service
//! splitwire-service start|stop  start or stop the installed service
//! splitwire-service update <package> <sha256>   (Linux) install a newer package, and restart the service
//! ```

mod clash;
#[cfg(test)]
mod e2e_tests;
mod engine;
mod firewall;
#[cfg(target_os = "linux")]
mod linux;
mod logs;
mod paths;
mod pipe;
#[cfg(target_os = "linux")]
mod systemd;
#[cfg(windows)]
mod win;
#[cfg(windows)]
mod winsvc;

/// The operating system's half of what the engine supervisor needs.
#[cfg(target_os = "linux")]
use linux as os;
#[cfg(windows)]
use win as os;
#[cfg(target_os = "linux")]
use systemd as service_manager;
#[cfg(windows)]
use winsvc as service_manager;

use std::process::ExitCode;
use std::sync::Arc;

use tokio::sync::watch;

use crate::engine::Engine;

const USAGE: &str = "\
Splitwire tunnel service

Usage: splitwire-service <command>

Commands:
  run         Run in this console (use an elevated terminal, or sudo)
  install     Install and start the service
  uninstall   Stop and remove the service
  start       Start the installed service
  stop        Stop the installed service

Environment:
  SPLITWIRE_SING_BOX   Path to the sing-box engine (default: next to this program)
  RUST_LOG             Log filter, e.g. debug";

fn main() -> ExitCode {
    let command = std::env::args().nth(1).unwrap_or_default();
    let result = match command.as_str() {
        "run" => run_console(),
        #[cfg(windows)]
        "service" => winsvc::dispatch(),
        "install" => service_manager::install(),
        "uninstall" => service_manager::uninstall(),
        "start" => service_manager::start(),
        "stop" => service_manager::stop(),
        #[cfg(target_os = "linux")]
        "update" => systemd::update(
            std::env::args_os().nth(2).unwrap_or_default().as_ref(),
            &std::env::args().nth(3).unwrap_or_default(),
        ),
        "" | "help" | "-h" | "--help" => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        other => {
            eprintln!("Unknown command \"{other}\"\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run_console() -> anyhow::Result<()> {
    logs::init_console_tracing();
    if !os::is_elevated() {
        tracing::warn!("Not running as administrator or root: tunnels will fail to start");
    }

    let runtime = tokio::runtime::Runtime::new()?;
    runtime.block_on(async {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        tokio::spawn(async move {
            asked_to_stop().await;
            tracing::info!("Shutting down");
            let _ = shutdown_tx.send(true);
        });
        serve(shutdown_rx).await
    })
}

/// Waits for Ctrl+C or, on Linux, for systemd to stop the service.
async fn asked_to_stop() {
    #[cfg(unix)]
    if let Ok(mut terminate) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = tokio::signal::ctrl_c() => {}
        }
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}

/// Waits until a package update has replaced this program and no tunnel is up.
/// systemd then starts the new version, without interrupting anything.
async fn updated_while_idle(engine: &Engine) {
    #[cfg(target_os = "linux")]
    if std::env::var_os("NOTIFY_SOCKET").is_none() {
        // Not started by systemd, so nothing would start it again.
        std::future::pending().await
    }
    #[cfg(target_os = "linux")]
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        use splitwire_core::ipc::ConnectionState::{Disconnected, Failed};
        let idle = matches!(engine.status().state, Disconnected | Failed);
        if idle && os::was_updated() {
            return;
        }
    }
    #[cfg(windows)]
    {
        let _ = engine;
        std::future::pending().await
    }
}

/// Runs the pipe server until `shutdown` flips to true, then stops any tunnel.
pub async fn serve(mut shutdown: watch::Receiver<bool>) -> anyhow::Result<()> {
    let engine = Arc::new(Engine::new(paths::sing_box_exe()?));
    tracing::info!(
        sing_box = %engine.sing_box_path().display(),
        version = engine.engine_version().unwrap_or("unknown"),
        "Splitwire service {} starting",
        env!("CARGO_PKG_VERSION"),
    );

    // In case a killed service left some behind.
    #[cfg(target_os = "linux")]
    if os::is_elevated() {
        os::DirectRoutes::clear();
    }

    let result = tokio::select! {
        result = pipe::serve(engine.clone()) => result,
        _ = shutdown.wait_for(|stop| *stop) => Ok(()),
        () = updated_while_idle(&engine) => {
            tracing::info!("Splitwire was updated; restarting on the new version");
            Ok(())
        }
    };

    engine.disconnect().await;
    tracing::info!("Service stopped");
    result
}
