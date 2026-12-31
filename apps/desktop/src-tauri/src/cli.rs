//! `splitwire connect` and friends, for keybindings and scripts on Linux.
//! Talks to the service directly, so it works whether or not the app is open.

use std::path::PathBuf;
use std::process::ExitCode;

use serde_json::json;
use splitwire_core::ipc::{Blocking, ConnectOptions, ConnectionState, EngineStatus, Health, Request, Response};
use splitwire_core::model::Tunnel;

use crate::service_client;
use crate::store::Store;

const USAGE: &str = "\
Splitwire: send the apps you choose through WireGuard

Usage:
  splitwire                      Open the app
  splitwire --hidden             Start in the tray
  splitwire connect [tunnel]     Connect (default: the tunnel used last)
  splitwire disconnect           Disconnect
  splitwire toggle [tunnel]      Disconnect, or connect if nothing is connected
  splitwire status [--json]      Show what's connected
  splitwire --version";

/// Runs a command, or returns `None` when the app itself should start.
pub fn run(args: &[String]) -> Option<ExitCode> {
    let command = args.first()?.as_str();
    let name = args.get(1).map(String::as_str);
    let work = async {
        match command {
            "connect" => connect(name).await,
            "disconnect" => disconnect().await,
            "toggle" => match engine_status().await? {
                status if is_wanted(&status) => disconnect().await,
                _ => connect(name).await,
            },
            _ => status(name == Some("--json")).await,
        }
    };
    let result = match command {
        "connect" | "disconnect" | "toggle" | "status" => {
            tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(Into::into).and_then(|rt| rt.block_on(work))
        }
        "--version" | "-V" => Ok(format!("splitwire {}", env!("CARGO_PKG_VERSION"))),
        "help" | "--help" | "-h" => Ok(USAGE.to_string()),
        "--hidden" => return None,
        other => {
            eprintln!("Unknown command \"{other}\"\n\n{USAGE}");
            return Some(ExitCode::from(2));
        }
    };
    Some(match result {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("splitwire: {error:#}");
            ExitCode::FAILURE
        }
    })
}

fn is_wanted(status: &EngineStatus) -> bool {
    matches!(status.state, ConnectionState::Connected | ConnectionState::Connecting | ConnectionState::Reconnecting)
}

async fn engine_status() -> anyhow::Result<EngineStatus> {
    match service_client::request(Request::GetStatus).await? {
        Response::Status { status } => Ok(status),
        _ => anyhow::bail!("unexpected reply from the Splitwire service"),
    }
}

async fn connect(name: Option<&str>) -> anyhow::Result<String> {
    let mut store = Store::load(data_dir()?)?;
    let tunnel = choose(&store.tunnels, name, store.settings.last_tunnel_id.as_deref())?.clone();
    if let Err(errors) = tunnel.validate() {
        anyhow::bail!("{} isn't set up right: {}", tunnel.name, errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("; "));
    }
    let (id, name) = (tunnel.id.clone(), tunnel.name.clone());
    let options = ConnectOptions { health_check: store.settings.health_check };
    // Saved first, so the app sees it when the service reports the tunnel.
    if store.settings.last_tunnel_id.as_deref() != Some(&id) {
        store.settings.last_tunnel_id = Some(id);
        store.save_settings()?;
    }
    service_client::request(Request::Connect { tunnel: Box::new(tunnel), options }).await?;
    Ok(format!("Connected to {name}"))
}

fn choose<'a>(tunnels: &'a [Tunnel], name: Option<&str>, last: Option<&str>) -> anyhow::Result<&'a Tunnel> {
    let found = match name {
        Some(name) => tunnels.iter().find(|t| t.name == name).or_else(|| tunnels.iter().find(|t| t.name.eq_ignore_ascii_case(name))),
        None => tunnels.iter().find(|t| Some(t.id.as_str()) == last).or(tunnels.first()),
    };
    found.ok_or_else(|| {
        let names: Vec<&str> = tunnels.iter().map(|t| t.name.as_str()).collect();
        match name {
            _ if names.is_empty() => anyhow::anyhow!("there are no tunnels yet; open Splitwire to add one"),
            name => anyhow::anyhow!("there's no tunnel named \"{}\" (you have: {})", name.unwrap_or_default(), names.join(", ")),
        }
    })
}

async fn disconnect() -> anyhow::Result<String> {
    service_client::request(Request::Disconnect).await?;
    Ok("Disconnected".into())
}

async fn status(as_json: bool) -> anyhow::Result<String> {
    let status = engine_status().await;
    if as_json {
        return Ok(match status {
            Ok(status) => serde_json::to_string(&status)?,
            Err(error) => json!({ "state": "unavailable", "error": format!("{error:#}") }).to_string(),
        });
    }
    status.map(|status| describe(&status))
}

fn describe(status: &EngineStatus) -> String {
    let name = status.tunnel_name.as_deref().unwrap_or("a tunnel");
    let error = status.error.as_deref().unwrap_or("unknown error");
    match status.state {
        ConnectionState::Disconnected => "Disconnected".into(),
        ConnectionState::Connecting => format!("Connecting to {name}"),
        ConnectionState::Connected => match &status.health {
            Health::Failing { message } => format!("Connected to {name}, but nothing gets through: {message}"),
            _ => format!("Connected to {name}"),
        },
        ConnectionState::Reconnecting => {
            let blocking = match status.blocking {
                Blocking::Off => "",
                Blocking::Apps => ", blocking its apps",
                Blocking::All => ", blocking all traffic",
            };
            format!("Reconnecting to {name}{blocking}: {error}")
        }
        ConnectionState::Disconnecting => format!("Disconnecting from {name}"),
        ConnectionState::Failed => format!("Couldn't connect to {name}: {error}"),
    }
}

/// The app's data folder, as Tauri's `app_local_data_dir` finds it.
fn data_dir() -> anyhow::Result<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share")))
        .ok_or_else(|| anyhow::anyhow!("HOME isn't set"))?;
    Ok(base.join("dev.splitwire.desktop"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_a_tunnel() {
        let tunnel = |id: &str, name: &str| {
            let key = splitwire_core::keys::generate_private_key();
            let text = format!("[Interface]\nPrivateKey={key}\nAddress=10.0.0.2/32\n[Peer]\nPublicKey={key}\nEndpoint=1.2.3.4:1\nAllowedIPs=0.0.0.0/0\n");
            Tunnel { id: id.into(), ..splitwire_core::wgconf::parse(&text, name).unwrap().tunnel }
        };
        let tunnels = [tunnel("a", "Work"), tunnel("b", "home"), tunnel("c", "work")];
        let id = |name, last| choose(&tunnels, name, last).map(|t| t.id.as_str()).map_err(|e| e.to_string());
        assert_eq!(id(Some("work"), None), Ok("c"));
        assert_eq!(id(Some("HOME"), None), Ok("b"));
        assert_eq!(id(None, Some("b")), Ok("b"));
        assert_eq!(id(None, Some("deleted")), Ok("a"));
        assert!(id(Some("lab"), None).unwrap_err().contains("Work, home, work"));
        assert!(choose(&[], None, None).is_err());
    }

    #[test]
    fn leaves_opening_the_app_alone() {
        assert!(run(&[]).is_none());
        assert!(run(&["--hidden".into()]).is_none());
        assert_eq!(run(&["conect".into()]), Some(ExitCode::from(2)));
    }
}
