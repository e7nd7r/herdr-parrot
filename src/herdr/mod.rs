//! Async client for Herdr's Unix socket.
//!
//! Herdr answers one JSON line per connection and then closes it, so every call
//! opens its own connection.

mod error;
mod process;
mod snapshot;

use std::{
    ffi::OsString,
    io,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
    time::timeout,
};

pub use error::HerdrError;
pub use process::ProcessInfo;
pub(crate) use snapshot::is_workspace_id;
pub use snapshot::{Agent, AgentStatus, Pane, Snapshot, Tab, Workspace, Worktree};

/// The oldest protocol with every method Parrot uses.
pub const MIN_PROTOCOL: u32 = 17;

/// Longest one call may take, unless [`HerdrClient::with_timeout`] changes it.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(3);
const DEFAULT_MAX_REPLY_BYTES: u64 = 8 * 1024 * 1024;

/// Client for one Herdr socket. Clones share the request counter.
#[derive(Debug, Clone)]
pub struct HerdrClient {
    socket: PathBuf,
    timeout: Duration,
    max_reply_bytes: u64,
    next_id: Arc<AtomicU64>,
}

/// What Herdr says about itself.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct HerdrInfo {
    /// Herdr's release, for example `0.7.5`.
    pub version: String,
    /// Version of the socket protocol.
    pub protocol: u32,
}

#[derive(Serialize)]
struct Request<'a, P> {
    id: &'a str,
    method: &'a str,
    params: P,
}

#[derive(Deserialize)]
struct Reply {
    id: String,
    result: Option<Value>,
    error: Option<RemoteError>,
}

#[derive(Deserialize)]
struct RemoteError {
    code: String,
    message: String,
}

impl HerdrClient {
    /// A client for the socket at `HERDR_SOCKET_PATH`, else
    /// `~/.config/herdr/herdr.sock`.
    #[must_use]
    pub fn from_env() -> Self {
        Self::new(socket_path(
            std::env::var_os("HERDR_SOCKET_PATH"),
            std::env::home_dir(),
        ))
    }

    /// A client for the socket at `socket`, with the default limits.
    #[must_use]
    pub fn new(socket: impl Into<PathBuf>) -> Self {
        Self {
            socket: socket.into(),
            timeout: DEFAULT_TIMEOUT,
            max_reply_bytes: DEFAULT_MAX_REPLY_BYTES,
            next_id: Arc::new(AtomicU64::new(1)),
        }
    }

    /// Limits how long one call may take, from connecting to the full reply.
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Limits the size of a reply line, its newline included.
    #[must_use]
    pub fn with_max_reply_bytes(mut self, bytes: u64) -> Self {
        self.max_reply_bytes = bytes;
        self
    }

    /// Sends one request on a fresh connection and decodes its result.
    ///
    /// # Errors
    ///
    /// Any [`HerdrError`] except `UnsupportedProtocol`: the protocol version is
    /// not checked here.
    pub async fn call<P: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        params: P,
    ) -> Result<R, HerdrError> {
        self.request(method, params, || ()).await
    }

    /// Sends one request, calling `before_write` once connected and just before
    /// the first byte goes out.
    pub(crate) async fn request<P: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        params: P,
        before_write: impl FnOnce(),
    ) -> Result<R, HerdrError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed).to_string();
        // Params that cannot be written as JSON are a bug in the caller, and
        // nothing has been sent yet.
        let mut line = serde_json::to_vec(&Request {
            id: &id,
            method,
            params,
        })
        .map_err(|e| HerdrError::Io(e.into()))?;
        line.push(b'\n');

        let reply = timeout(self.timeout, self.exchange(&line, before_write))
            .await
            .map_err(|_| HerdrError::Timeout)??;
        decode(&reply, &id)
    }

    /// Asks Herdr for its version and protocol.
    ///
    /// # Errors
    ///
    /// As for [`call`](Self::call).
    pub async fn ping(&self) -> Result<HerdrInfo, HerdrError> {
        #[derive(Serialize)]
        struct NoParams {}
        self.call("ping", NoParams {}).await
    }

    /// Asks Herdr for everything open right now.
    ///
    /// # Errors
    ///
    /// As for [`call`](Self::call).
    pub async fn snapshot(&self) -> Result<Snapshot, HerdrError> {
        #[derive(Serialize)]
        struct NoParams {}
        #[derive(Deserialize)]
        struct Reply {
            snapshot: Snapshot,
        }
        let reply: Reply = self.call("session.snapshot", NoParams {}).await?;
        Ok(reply.snapshot)
    }

    /// Asks Herdr what runs in the pane with this id.
    ///
    /// # Errors
    ///
    /// As for [`call`](Self::call).
    pub async fn process_info(&self, pane_id: &str) -> Result<ProcessInfo, HerdrError> {
        #[derive(Serialize)]
        struct Params<'a> {
            pane_id: &'a str,
        }
        #[derive(Deserialize)]
        struct Reply {
            process_info: ProcessInfo,
        }
        let reply: Reply = self.call("pane.process_info", Params { pane_id }).await?;
        Ok(reply.process_info)
    }

    /// Writes one line and reads one line, newline included.
    async fn exchange(
        &self,
        line: &[u8],
        before_write: impl FnOnce(),
    ) -> Result<Vec<u8>, HerdrError> {
        let mut stream = UnixStream::connect(&self.socket)
            .await
            .map_err(|e| match e.kind() {
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => {
                    HerdrError::NotRunning
                }
                _ => HerdrError::Io(e),
            })?;
        // Before, not after: a write cut short may still have been read.
        before_write();
        stream.write_all(line).await.map_err(HerdrError::Io)?;

        let mut reply = Vec::new();
        BufReader::new(stream.take(self.max_reply_bytes))
            .read_until(b'\n', &mut reply)
            .await
            .map_err(HerdrError::Io)?;
        if reply.ends_with(b"\n") {
            return Ok(reply);
        }
        // Without its newline the reply may be cut short, even if it parses.
        Err(HerdrError::Malformed(
            if reply.len() as u64 >= self.max_reply_bytes {
                format!("longer than {} bytes", self.max_reply_bytes)
            } else {
                format!(
                    "connection closed after {} bytes without a newline",
                    reply.len()
                )
            },
        ))
    }
}

fn socket_path(from_env: Option<OsString>, home: Option<PathBuf>) -> PathBuf {
    match from_env {
        Some(path) if !path.is_empty() => path.into(),
        // Without a home directory the path is relative and connecting to it
        // reports Herdr as not running.
        _ => home.unwrap_or_default().join(".config/herdr/herdr.sock"),
    }
}

fn decode<R: DeserializeOwned>(line: &[u8], id: &str) -> Result<R, HerdrError> {
    let reply: Reply = serde_json::from_slice(line).map_err(|e| describe("reply", &e))?;
    match reply {
        // Herdr leaves the id empty when it could not parse the request. The
        // connection carried only this request, so the refusal is ours.
        Reply {
            id: got,
            error: Some(RemoteError { code, message }),
            ..
        } if got == id || got.is_empty() => Err(HerdrError::Remote { code, message }),
        Reply { id: got, .. } if got != id => Err(HerdrError::Malformed(
            "reply id does not match the request".into(),
        )),
        Reply {
            result: Some(result),
            ..
        } => serde_json::from_value(result).map_err(|e| describe("result", &e)),
        _ => Err(HerdrError::Malformed("neither result nor error".into())),
    }
}

/// Describes a decoding failure without serde's own message, which quotes the
/// offending value.
fn describe(what: &str, error: &serde_json::Error) -> HerdrError {
    HerdrError::Malformed(format!(
        "{what} has a {:?} error at line {} column {}",
        error.classify(),
        error.line(),
        error.column()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_path_prefers_the_environment_over_the_home_folder() {
        let home = || Some(PathBuf::from("/home/polly"));
        let default = PathBuf::from("/home/polly/.config/herdr/herdr.sock");

        assert_eq!(
            socket_path(Some("/run/h.sock".into()), home()),
            PathBuf::from("/run/h.sock")
        );
        assert_eq!(socket_path(None, home()), default);
        assert_eq!(socket_path(Some("".into()), home()), default);
    }
}
