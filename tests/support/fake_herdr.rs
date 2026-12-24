//! A scripted stand-in for Herdr's socket: one request line in, one reply out,
//! then the connection closes.

use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    task::JoinHandle,
};

use super::TempDir;

/// What the fake does with one request.
#[derive(Debug, Clone)]
pub enum Reply {
    /// A success reply that echoes the request id.
    Result(Value),
    /// An error reply that echoes the request id.
    Error {
        /// Herdr's error code.
        code: &'static str,
        /// Herdr's error message.
        message: &'static str,
    },
    /// A success reply that echoes the request id, after a wait.
    Slow(Duration, Value),
    /// These exact bytes, then close.
    Raw(Vec<u8>),
    /// These exact bytes, then keep the connection open without closing it.
    RawThenHang(Vec<u8>),
}

/// The running fake; stops accepting when dropped.
#[derive(Debug)]
pub struct FakeHerdr {
    dir: TempDir,
    // One entry per accepted connection, so the length counts connections.
    requests: Arc<Mutex<Vec<Value>>>,
    accept_loop: JoinHandle<()>,
}

impl FakeHerdr {
    /// Listens on a fresh socket and answers every request with `script`.
    pub fn start(script: impl Fn(&Value) -> Reply + Send + Sync + 'static) -> io::Result<Self> {
        let dir = TempDir::new()?;
        let listener = UnixListener::bind(socket_in(dir.path()))?;
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        let script = Arc::new(script);
        let accept_loop = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (seen, script) = (Arc::clone(&seen), Arc::clone(&script));
                // A client may give up mid-exchange; that is not the fake's failure.
                tokio::spawn(async move {
                    let _ = answer(stream, &seen, &*script).await;
                });
            }
        });
        Ok(Self {
            dir,
            requests,
            accept_loop,
        })
    }

    /// Path of the listening socket.
    pub fn socket(&self) -> PathBuf {
        socket_in(self.dir.path())
    }

    /// Every request received so far, in order, one per connection.
    pub fn requests(&self) -> Vec<Value> {
        self.requests.lock().unwrap().clone()
    }

    /// The method of every request received so far, in order.
    pub fn methods(&self) -> Vec<String> {
        self.requests()
            .iter()
            .map(|r| r["method"].as_str().unwrap_or("<no method>").to_owned())
            .collect()
    }
}

impl Drop for FakeHerdr {
    fn drop(&mut self) {
        self.accept_loop.abort();
    }
}

fn socket_in(dir: &Path) -> PathBuf {
    dir.join("h.sock")
}

async fn answer(
    mut stream: UnixStream,
    seen: &Mutex<Vec<Value>>,
    script: &(impl Fn(&Value) -> Reply + ?Sized),
) -> io::Result<()> {
    let mut line = String::new();
    BufReader::new(&mut stream).read_line(&mut line).await?;
    let request: Value = serde_json::from_str(&line)?;
    seen.lock().unwrap().push(request.clone());

    let id = &request["id"];
    match script(&request) {
        Reply::Result(result) => {
            write_line(&mut stream, &json!({ "id": id, "result": result })).await
        }
        Reply::Slow(wait, result) => {
            tokio::time::sleep(wait).await;
            write_line(&mut stream, &json!({ "id": id, "result": result })).await
        }
        Reply::Error { code, message } => {
            let error = json!({ "code": code, "message": message });
            write_line(&mut stream, &json!({ "id": id, "error": error })).await
        }
        Reply::Raw(bytes) => stream.write_all(&bytes).await,
        Reply::RawThenHang(bytes) => {
            stream.write_all(&bytes).await?;
            std::future::pending().await
        }
    }
}

async fn write_line(stream: &mut UnixStream, reply: &Value) -> io::Result<()> {
    stream.write_all(format!("{reply}\n").as_bytes()).await
}
