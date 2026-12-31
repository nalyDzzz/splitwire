//! Named pipe (Windows) or Unix socket (Linux) server: one JSON request and one JSON response per connection.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
#[cfg(windows)]
use splitwire_core::consts::PIPE_NAME;
use splitwire_core::consts::PROTOCOL_VERSION;
#[cfg(target_os = "linux")]
use splitwire_core::consts::SOCKET_PATH;
use splitwire_core::ipc::{self, Request, Response, MAX_MESSAGE_BYTES};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

use crate::engine::Engine;

/// SYSTEM and Administrators get full control; interactive users (the person
/// at the keyboard, including over Remote Desktop) may read and write.
/// Network logons and services running as other accounts can't connect.
#[cfg(windows)]
const PIPE_SDDL: &str = "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)";

const READ_TIMEOUT: Duration = Duration::from_secs(10);

#[cfg(windows)]
pub async fn serve(engine: Arc<Engine>) -> anyhow::Result<()> {
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};

    let security = crate::win::SecurityAttributes::from_sddl(PIPE_SDDL)?;
    let create = |first: bool| -> std::io::Result<NamedPipeServer> {
        let mut options = ServerOptions::new();
        options.first_pipe_instance(first).reject_remote_clients(true);
        // SAFETY: `security` outlives every pipe instance created here.
        unsafe { options.create_with_security_attributes_raw(PIPE_NAME, security.as_ptr()) }
    };

    let mut server = create(true).with_context(|| {
        format!("couldn't create {PIPE_NAME}; is another Splitwire service already running? (try `splitwire-service stop`)")
    })?;
    tracing::info!("Listening on {PIPE_NAME}");

    loop {
        server.connect().await.context("pipe connect failed")?;
        let client = server;
        server = create(false).context("couldn't create the next pipe instance")?;
        let engine = engine.clone();
        tokio::spawn(async move {
            if let Err(error) = handle(client, &engine, true).await {
                tracing::debug!("pipe client error: {error:#}");
            }
        });
    }
}

#[cfg(target_os = "linux")]
pub async fn serve(engine: Arc<Engine>) -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    use tokio::net::{UnixListener, UnixStream};

    let path = std::path::Path::new(SOCKET_PATH);
    if UnixStream::connect(path).await.is_ok() {
        anyhow::bail!("another Splitwire service is already running (try `splitwire-service stop`)");
    }
    // Left behind by a service that was killed.
    let _ = std::fs::remove_file(path);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("couldn't create {} (run this as root)", dir.display()))?;
    }
    let listener = UnixListener::bind(path).with_context(|| format!("couldn't listen on {SOCKET_PATH}"))?;
    // Anyone may connect; the kernel says who they are, and that decides.
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666))?;
    tracing::info!("Listening on {SOCKET_PATH}");
    crate::linux::notify_ready();

    loop {
        let client = match listener.accept().await {
            Ok((client, _)) => client,
            // Out of file descriptors, say. Don't take the tunnel down for it.
            Err(error) => {
                tracing::warn!("couldn't accept a connection: {error}");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let engine = engine.clone();
        tokio::spawn(async move {
            let allowed = client.peer_cred().is_ok_and(|peer| crate::linux::may_control(peer.uid()));
            if let Err(error) = handle(client, &engine, allowed).await {
                tracing::debug!("socket client error: {error:#}");
            }
        });
    }
}

/// Callers that aren't `allowed` get an error, after their request is read:
/// closing the connection with it unread could drop the reply.
async fn handle<S>(stream: S, engine: &Engine, allowed: bool) -> anyhow::Result<()>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let (reader, mut writer) = tokio::io::split(stream);
    let mut reader = BufReader::new(reader.take(MAX_MESSAGE_BYTES as u64));
    let mut line = String::new();
    tokio::time::timeout(READ_TIMEOUT, reader.read_line(&mut line))
        .await
        .context("timed out reading request")??;

    let response = match serde_json::from_str::<Request>(&line) {
        _ if !allowed => {
            Response::Error { message: "Only people logged in at this computer can use the Splitwire service".into() }
        }
        Ok(request) => dispatch(request, engine).await,
        Err(error) => Response::Error { message: format!("Bad request: {error}") },
    };
    writer.write_all(&ipc::encode(&response)).await?;
    writer.flush().await?;
    Ok(())
}

async fn dispatch(request: Request, engine: &Engine) -> Response {
    match request {
        Request::Hello => Response::Hello {
            protocol: PROTOCOL_VERSION,
            service_version: env!("CARGO_PKG_VERSION").to_string(),
            engine_version: engine.engine_version().map(str::to_string),
        },
        Request::GetStatus => Response::Status { status: engine.status() },
        Request::Connect { tunnel, options } => match engine.connect(*tunnel, options).await {
            Ok(()) => Response::Ok,
            Err(message) => Response::Error { message },
        },
        Request::Disconnect => {
            engine.disconnect().await;
            Response::Ok
        }
        Request::GetConnections => Response::Connections { connections: engine.connections() },
        Request::GetLogs { after } => Response::Logs { entries: engine.logs(after) },
    }
}
