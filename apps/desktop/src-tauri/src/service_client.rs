//! Talks to the Splitwire service over its named pipe or Unix socket.

use std::time::Duration;

use serde::Serialize;
use splitwire_core::ipc::{self, EngineStatus, Request, Response, MAX_MESSAGE_BYTES};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};

/// Starting a tunnel waits on the service, which may stop the previous tunnel
/// (up to 10 s), look up the server (10 s) and start sing-box (20 s).
/// Everything else is quick.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(60);
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("the Splitwire service isn't running")]
    NotRunning,
    #[error("the Splitwire service didn't respond in time")]
    Timeout,
    #[error("{0}")]
    Service(String),
    #[error("couldn't talk to the Splitwire service: {0}")]
    Io(#[from] std::io::Error),
    #[error("unexpected reply from the Splitwire service")]
    Protocol,
}

pub async fn request(request: Request) -> Result<Response, ClientError> {
    let timeout = if matches!(request, Request::Connect { .. }) { CONNECT_TIMEOUT } else { DEFAULT_TIMEOUT };
    match tokio::time::timeout(timeout, exchange(&request)).await {
        Ok(Ok(Response::Error { message })) => Err(ClientError::Service(message)),
        Ok(result) => result,
        Err(_) => Err(ClientError::Timeout),
    }
}

#[cfg(windows)]
async fn exchange(request: &Request) -> Result<Response, ClientError> {
    use splitwire_core::consts::PIPE_NAME;
    use tokio::net::windows::named_pipe::ClientOptions;
    const ERROR_FILE_NOT_FOUND: i32 = 2;
    const ERROR_PIPE_BUSY: i32 = 231;

    let pipe = loop {
        match ClientOptions::new().open(PIPE_NAME) {
            Ok(pipe) => break pipe,
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            Err(e) if e.raw_os_error() == Some(ERROR_FILE_NOT_FOUND) => return Err(ClientError::NotRunning),
            Err(e) => return Err(e.into()),
        }
    };

    converse(pipe, request).await
}

#[cfg(unix)]
async fn exchange(request: &Request) -> Result<Response, ClientError> {
    use std::io::ErrorKind;

    match tokio::net::UnixStream::connect(splitwire_core::consts::SOCKET_PATH).await {
        Ok(socket) => converse(socket, request).await,
        // Refused: the service stopped without removing its socket.
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) => Err(ClientError::NotRunning),
        Err(e) => Err(e.into()),
    }
}

async fn converse(stream: impl AsyncRead + AsyncWrite, request: &Request) -> Result<Response, ClientError> {
    let (reader, mut writer) = tokio::io::split(stream);
    writer.write_all(&ipc::encode(request)).await?;
    writer.flush().await?;
    let mut line = String::new();
    BufReader::new(reader.take(MAX_MESSAGE_BYTES as u64)).read_line(&mut line).await?;
    serde_json::from_str(&line).map_err(|_| ClientError::Protocol)
}

/// What the UI shows about the service. Mirrors `ServiceStatus` in types.ts.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ServiceStatus {
    NotInstalled,
    Stopped,
    Unreachable { message: String },
    Running { service_version: String, engine_version: Option<String>, status: Box<EngineStatus> },
}

impl ServiceStatus {
    pub fn engine(&self) -> Option<&EngineStatus> {
        match self {
            ServiceStatus::Running { status, .. } => Some(status.as_ref()),
            _ => None,
        }
    }
}

/// Versions are cached between polls; pass `None` to fetch them.
pub async fn probe(versions: &mut Option<(String, Option<String>)>) -> ServiceStatus {
    if versions.is_none() {
        match request(Request::Hello).await {
            Ok(Response::Hello { service_version, engine_version, .. }) => {
                *versions = Some((service_version, engine_version));
            }
            Ok(_) => return ServiceStatus::Unreachable { message: ClientError::Protocol.to_string() },
            Err(ClientError::NotRunning) => return installed_state(),
            Err(e) => return ServiceStatus::Unreachable { message: e.to_string() },
        }
    }

    match request(Request::GetStatus).await {
        Ok(Response::Status { status }) => {
            let (service_version, engine_version) = versions.clone().unwrap_or_default();
            ServiceStatus::Running { service_version, engine_version, status: Box::new(status) }
        }
        Ok(_) => ServiceStatus::Unreachable { message: ClientError::Protocol.to_string() },
        Err(ClientError::NotRunning) => {
            *versions = None;
            installed_state()
        }
        Err(e) => {
            *versions = None;
            ServiceStatus::Unreachable { message: e.to_string() }
        }
    }
}

/// When nothing answers: is the service installed at all?
#[cfg(windows)]
fn installed_state() -> ServiceStatus {
    use splitwire_core::consts::SERVICE_NAME;
    use windows_service::service::ServiceAccess;
    use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

    let Ok(manager) = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT) else {
        return ServiceStatus::Stopped;
    };
    match manager.open_service(SERVICE_NAME, ServiceAccess::QUERY_STATUS) {
        Ok(_) => ServiceStatus::Stopped,
        Err(_) => ServiceStatus::NotInstalled,
    }
}

/// The package brings the unit; "installed" means someone turned it on.
#[cfg(unix)]
fn installed_state() -> ServiceStatus {
    let unit = splitwire_core::consts::SYSTEMD_UNIT;
    let enabled = std::path::Path::new("/etc/systemd/system/multi-user.target.wants").join(unit);
    match enabled.symlink_metadata() {
        Ok(_) => ServiceStatus::Stopped,
        Err(_) => ServiceStatus::NotInstalled,
    }
}
