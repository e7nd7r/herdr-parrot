//! Local control socket: how the command line reaches a running `serve`.
//!
//! While `serve` runs it is the only writer of the OAuth state, and the pending
//! sign-in code exists only in its memory, so the command line asks it instead
//! of touching either. Whoever can open the socket can approve sign-ins; the
//! private folder and the socket's mode keep that to the user.

use std::{
    fs, io,
    os::unix::fs::{FileTypeExt, PermissionsExt},
    path::{Path, PathBuf},
    time::Duration,
};

use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    time::timeout,
};

use crate::oauth::{
    OAuth,
    state::{StateError, write_error},
};

const SOCKET: &str = "control.sock";
/// Longest message in either direction.
const MAX_LINE: u64 = 256;
const PATIENCE: Duration = Duration::from_secs(10);

/// What the command line can ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// A new sign-in code.
    SignInCode,
    /// Sign every client out.
    Revoke,
}

impl Command {
    fn name(self) -> &'static str {
        match self {
            Self::SignInCode => "sign-in-code",
            Self::Revoke => "revoke",
        }
    }

    fn parse(line: &str) -> Option<Self> {
        [Self::SignInCode, Self::Revoke]
            .into_iter()
            .find(|command| command.name() == line)
    }
}

/// Why a command was not carried out.
#[derive(Debug, thiserror::Error)]
pub enum ControlError {
    /// Nothing answers on the socket.
    #[error("herdr-parrot is not running: start it with `herdr-parrot serve`")]
    NotRunning,
    /// The connection failed or broke off.
    #[error("cannot talk to the running herdr-parrot: {0}")]
    Io(#[from] io::Error),
    /// The server tried and failed; its log says why.
    #[error("the running herdr-parrot could not do it; see its log")]
    Failed,
}

/// The listening socket. Removed when dropped.
#[derive(Debug)]
pub struct ControlSocket {
    listener: UnixListener,
    path: PathBuf,
}

impl ControlSocket {
    /// Listens in `dir`. The caller must hold the state lock: a socket already
    /// there is then known to be left over from a server that was killed.
    ///
    /// # Errors
    /// When the socket cannot be created.
    pub fn bind(dir: &Path) -> Result<Self, StateError> {
        let path = dir.join(SOCKET);
        let bind = || {
            let leftover = fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_socket());
            if leftover {
                fs::remove_file(&path)?;
            }
            let listener = UnixListener::bind(&path)?;
            // Until this line the folder's mode alone keeps others out.
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
            Ok(listener)
        };
        let listener = bind().map_err(write_error(dir, &path))?;
        Ok(Self { listener, path })
    }

    /// Answers commands until the task is dropped.
    pub async fn run(self, oauth: OAuth) {
        loop {
            match self.listener.accept().await {
                Ok((stream, _)) => {
                    let oauth = oauth.clone();
                    tokio::spawn(async move {
                        if let Ok(Err(error)) = timeout(PATIENCE, answer(stream, &oauth)).await {
                            tracing::warn!(%error, "control connection failed");
                        }
                    });
                }
                Err(error) => {
                    tracing::error!(%error, "cannot accept control connections");
                    // Usually out of file descriptors; retrying at once would spin.
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    }
}

impl Drop for ControlSocket {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

async fn answer(mut stream: UnixStream, oauth: &OAuth) -> io::Result<()> {
    let line = read_line(&mut stream).await?;
    let command = Command::parse(&line);
    let reply = match command {
        Some(Command::SignInCode) => oauth.new_sign_in_code().await.ok(),
        Some(Command::Revoke) => oauth.revoke_all().await.ok().map(|()| String::new()),
        None => None,
    };
    let outcome = if reply.is_some() { "done" } else { "failed" };
    tracing::info!(command = command.map(Command::name), outcome, "control");
    let reply = reply.map_or("failed\n".to_owned(), |text| format!("ok {text}\n"));
    stream.write_all(reply.as_bytes()).await
}

/// Sends `command` to the server running in `dir` and returns its answer: the
/// sign-in code, or nothing.
///
/// # Errors
/// See [`ControlError`].
pub async fn request(dir: &Path, command: Command) -> Result<String, ControlError> {
    let exchange = async {
        let mut stream = match UnixStream::connect(dir.join(SOCKET)).await {
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) =>
            {
                return Err(ControlError::NotRunning);
            }
            stream => stream?,
        };
        stream
            .write_all(format!("{}\n", command.name()).as_bytes())
            .await?;
        let reply = read_line(&mut stream).await?;
        let text = reply.strip_prefix("ok ").ok_or(ControlError::Failed)?;
        Ok(text.to_owned())
    };
    timeout(PATIENCE, exchange)
        .await
        .unwrap_or_else(|_| Err(io::Error::from(io::ErrorKind::TimedOut).into()))
}

/// One line without its end.
async fn read_line(stream: &mut UnixStream) -> io::Result<String> {
    let mut line = String::new();
    BufReader::new(stream.take(MAX_LINE))
        .read_line(&mut line)
        .await?;
    match line.strip_suffix('\n') {
        Some(line) => Ok(line.to_owned()),
        None => Err(io::ErrorKind::UnexpectedEof.into()),
    }
}
