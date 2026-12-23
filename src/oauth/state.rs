//! `signing.key` and `tokens.json`: loading, startup checks and writing.
//!
//! Reading needs only the folder. Writing needs a [`StateStore`], which holds
//! the folder's lock, so two processes can never interleave their writes.

use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::{access::SigningKey, is_lower_hex, random_bytes, to_hex};

const SIGNING_KEY: &str = "signing.key";
const TOKENS: &str = "tokens.json";
const LOCK: &str = "state.lock";
/// Static-token file that OAuth replaces.
const CREDENTIALS: &str = "credentials";

/// Why the state could not be used. Messages name the fix and never the content.
#[derive(Debug, thiserror::Error)]
pub enum StateError {
    /// Neither state file exists.
    #[error("{SIGNING_KEY} and {TOKENS} are missing: run `herdr-parrot init`")]
    NotInitialized,
    /// A state file does not exist. A plain `init` refuses when the other one does.
    #[error("{file} is missing: run `herdr-parrot init --force`")]
    Missing {
        /// File name.
        file: &'static str,
    },
    /// A state file does not have the expected content.
    #[error("{file} is malformed: run `herdr-parrot init --force`")]
    Malformed {
        /// File name.
        file: &'static str,
    },
    /// Others can read or write a secret.
    #[error("{} has mode {found:o}, open to others: run `chmod {expected:o} {}`", path.display(), path.display())]
    LoosePermissions {
        /// Offending file or folder.
        path: PathBuf,
        /// Its mode.
        found: u32,
        /// The mode it should have.
        expected: u32,
    },
    /// The folder's mode keeps its owner from writing.
    #[error("cannot write to {}: the folder needs owner write permission, run `chmod 700 {}`", path.display(), path.display())]
    FolderNotWritable {
        /// The state folder.
        path: PathBuf,
    },
    /// The static-token file is still on disk.
    #[error("a static-token `credentials` file is still there: run `herdr-parrot init --force`")]
    LeftoverCredentials,
    /// Another process is the writer.
    #[error("another herdr-parrot process holds {LOCK}")]
    Locked,
    /// Refusing to overwrite existing state.
    #[error("{file} already exists: use `herdr-parrot init --force` to replace it")]
    AlreadyInitialized {
        /// File name.
        file: &'static str,
    },
    /// Reading or writing failed.
    #[error("cannot access {}", path.display())]
    Io {
        /// File or folder involved.
        path: PathBuf,
        /// Cause.
        #[source]
        source: io::Error,
    },
    /// The operating system's random source failed.
    #[error("no random source")]
    Random(#[from] getrandom::Error),
}

/// Content of `tokens.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokensFile {
    /// Every refresh token that has not expired, rotated ones included.
    pub refresh_tokens: Vec<RefreshEntry>,
}

/// One refresh token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefreshEntry {
    /// Hash of the token; the token itself is never stored.
    pub sha256: String,
    /// Shared by all tokens descending from one authorization code.
    pub family: String,
    /// Client the token was issued to.
    pub client_id: String,
    /// Unix seconds.
    pub expires_at: u64,
    /// True once exchanged. Kept so that presenting it again is recognized as reuse.
    pub rotated: bool,
}

/// Checks everything `serve` needs before it listens.
///
/// # Errors
/// The first problem found, with its fix in the message.
pub fn check_startup(dir: &Path) -> Result<(), StateError> {
    require_private(dir, 0o700)?;
    // Checked before missing files: someone moving from the static token has
    // neither, and a plain `init` would leave the old secret on disk.
    let credentials = dir.join(CREDENTIALS);
    match fs::symlink_metadata(&credentials) {
        Ok(_) => return Err(StateError::LeftoverCredentials),
        Err(source) if source.kind() == io::ErrorKind::NotFound => {}
        Err(source) => {
            return Err(StateError::Io {
                path: credentials,
                source,
            });
        }
    }
    if !exists(dir, SIGNING_KEY) && !exists(dir, TOKENS) {
        return Err(StateError::NotInitialized);
    }
    for file in [SIGNING_KEY, TOKENS] {
        match require_private(&dir.join(file), 0o600) {
            Err(StateError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
                return Err(StateError::Missing { file });
            }
            result => result?,
        }
    }
    load_signing_key(dir)?;
    load_tokens(dir)?;
    Ok(())
}

/// Whether anything, even a dangling link, is at `dir/file`.
fn exists(dir: &Path, file: &str) -> bool {
    fs::symlink_metadata(dir.join(file)).is_ok()
}

fn require_private(path: &Path, expected: u32) -> Result<(), StateError> {
    let metadata = fs::metadata(path).map_err(io_error(path))?;
    let found = metadata.permissions().mode() & 0o777;
    if found & 0o077 != 0 {
        return Err(StateError::LoosePermissions {
            path: path.to_owned(),
            found,
            expected,
        });
    }
    Ok(())
}

/// Reads the signing key.
///
/// # Errors
/// When the file is missing, unreadable or not a key.
pub fn load_signing_key(dir: &Path) -> Result<SigningKey, StateError> {
    parse_signing_key(dir, fs::read(dir.join(SIGNING_KEY)))
}

/// [`load_signing_key`] for request handlers: does not block the runtime.
///
/// # Errors
/// As [`load_signing_key`].
pub async fn read_signing_key(dir: &Path) -> Result<SigningKey, StateError> {
    parse_signing_key(dir, tokio::fs::read(dir.join(SIGNING_KEY)).await)
}

fn parse_signing_key(dir: &Path, read: io::Result<Vec<u8>>) -> Result<SigningKey, StateError> {
    let bytes = read.map_err(read_error(dir, SIGNING_KEY))?;
    std::str::from_utf8(&bytes)
        .ok()
        .and_then(|text| SigningKey::from_hex(text.trim_ascii_end()))
        .ok_or(StateError::Malformed { file: SIGNING_KEY })
}

/// Reads the refresh-token state.
///
/// # Errors
/// When the file is missing, unreadable or malformed.
pub fn load_tokens(dir: &Path) -> Result<TokensFile, StateError> {
    let bytes = fs::read(dir.join(TOKENS)).map_err(read_error(dir, TOKENS))?;
    serde_json::from_slice::<TokensFile>(&bytes)
        .ok()
        .filter(|tokens| {
            let valid =
                |e: &RefreshEntry| is_lower_hex(&e.sha256, 64) && is_lower_hex(&e.family, 32);
            tokens.refresh_tokens.iter().all(valid)
        })
        .ok_or(StateError::Malformed { file: TOKENS })
}

/// The only way to write state. Holds the folder's lock until dropped.
#[derive(Debug)]
pub struct StateStore {
    dir: PathBuf,
    _lock: File,
}

impl StateStore {
    /// Takes the lock without waiting.
    ///
    /// # Errors
    /// [`StateError::Locked`] when another process is the writer, or an I/O error.
    pub fn open(dir: &Path) -> Result<Self, StateError> {
        let path = dir.join(LOCK);
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(&path)
            .map_err(write_error(dir, &path))?;
        match lock.try_lock() {
            Ok(()) => Ok(Self {
                dir: dir.to_owned(),
                _lock: lock,
            }),
            Err(TryLockError::WouldBlock) => Err(StateError::Locked),
            Err(TryLockError::Error(source)) => Err(StateError::Io { path, source }),
        }
    }

    /// The state folder.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Creates a new key and an empty token list. With `force`, replaces
    /// existing state and deletes the static-token file.
    ///
    /// # Errors
    /// [`StateError::AlreadyInitialized`] when state exists and `force` is
    /// false, or a write error.
    pub fn initialize(&self, force: bool) -> Result<(), StateError> {
        if !force {
            for file in [SIGNING_KEY, TOKENS] {
                if exists(&self.dir, file) {
                    return Err(StateError::AlreadyInitialized { file });
                }
            }
        }
        self.revoke_all()?;
        if force {
            let path = self.dir.join(CREDENTIALS);
            match fs::remove_file(&path) {
                Err(source) if source.kind() != io::ErrorKind::NotFound => {
                    return Err(write_error(&self.dir, &path)(source));
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Replaces `tokens.json`.
    ///
    /// # Errors
    /// When writing fails.
    pub fn save_tokens(&self, tokens: &TokensFile) -> Result<(), StateError> {
        let mut json = serde_json::json!(tokens).to_string();
        json.push('\n');
        write_atomic(&self.dir, TOKENS, json.as_bytes())
    }

    /// Drops expired refresh tokens and returns how many there were.
    ///
    /// # Errors
    /// When the state cannot be read or written.
    pub fn prune(&self, now: u64) -> Result<usize, StateError> {
        let mut tokens = load_tokens(&self.dir)?;
        let before = tokens.refresh_tokens.len();
        tokens.refresh_tokens.retain(|entry| entry.expires_at > now);
        let pruned = before - tokens.refresh_tokens.len();
        if pruned > 0 {
            self.save_tokens(&tokens)?;
        }
        Ok(pruned)
    }

    /// Forgets every refresh token and replaces the signing key, which
    /// invalidates every access token.
    ///
    /// # Errors
    /// When either write fails. Both are attempted regardless, so one failure
    /// still revokes as much as possible.
    pub fn revoke_all(&self) -> Result<(), StateError> {
        let tokens = self.save_tokens(&TokensFile::default());
        let key = SigningKey::generate()
            .map_err(StateError::from)
            .and_then(|key| {
                write_atomic(
                    &self.dir,
                    SIGNING_KEY,
                    format!("{}\n", key.to_hex()).as_bytes(),
                )
            });
        tokens.and(key)
    }
}

/// Replaces `dir/name` so that a reader sees the old or the new content, never
/// a mix, and the file is never open to others.
fn write_atomic(dir: &Path, name: &str, content: &[u8]) -> Result<(), StateError> {
    let temporary = dir.join(format!(".{name}.{}", to_hex(&random_bytes::<8>()?)));
    // `create_new` fails on anything already at that path, links included.
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)
        .map_err(write_error(dir, &temporary))?;
    let result = file
        .write_all(content)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&temporary, dir.join(name)));
    if let Err(source) = result {
        let _ = fs::remove_file(&temporary);
        return Err(StateError::Io {
            path: dir.join(name),
            source,
        });
    }
    // The rename itself is only durable once the folder is synced.
    File::open(dir)
        .and_then(|dir| dir.sync_all())
        .map_err(io_error(dir))
}

fn io_error(path: &Path) -> impl FnOnce(io::Error) -> StateError {
    let path = path.to_owned();
    move |source| StateError::Io { path, source }
}

/// Like [`io_error`], but recognizes a folder too strict to write in: startup
/// accepts one, and "permission denied" on a temporary file would not say why.
fn write_error(dir: &Path, path: &Path) -> impl FnOnce(io::Error) -> StateError {
    move |source| {
        let read_only = source.kind() == io::ErrorKind::PermissionDenied
            && fs::metadata(dir).is_ok_and(|folder| folder.permissions().mode() & 0o200 == 0);
        if read_only {
            StateError::FolderNotWritable {
                path: dir.to_owned(),
            }
        } else {
            StateError::Io {
                path: path.to_owned(),
                source,
            }
        }
    }
}

fn read_error(dir: &Path, file: &'static str) -> impl FnOnce(io::Error) -> StateError {
    let path = dir.join(file);
    move |source| match source.kind() {
        io::ErrorKind::NotFound => StateError::Missing { file },
        _ => StateError::Io { path, source },
    }
}
