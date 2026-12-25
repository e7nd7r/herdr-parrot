//! Parrot's configuration folder and `config.toml`.
//!
//! Secrets live in files of their own next to it, so that the settings can be
//! versioned with a user's dotfiles, and no secret passes through the settings
//! loader, where an environment variable could override it or a dump could
//! show it.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    net::SocketAddr,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

use axum::http::{Uri, uri::Authority};
use figment::{
    Figment,
    providers::{Env, Format, Serialized, Toml},
};
use reqwest::Url;
use serde::{Deserialize, Deserializer, Serialize};

use crate::{
    mcp::{WorkspacePolicy, expand_home},
    oauth::state::{StateError, StateStore},
};

const FOLDER_MODE: u32 = 0o700;
const SECRET_MODE: u32 = 0o600;
const CONFIG_MODE: u32 = 0o644;

/// The file `init` writes. It must parse to `Settings::default()`.
const DEFAULT_CONFIG: &str = r#"# Address Parrot listens on. Must be a loopback address.
listen = "127.0.0.1:8787"

# Public base URL of the tunnel, https only, e.g. "https://laptop.example.ts.net".
# Required. Clients connect to this address followed by /mcp.
public_url = ""

# Extra hostnames, e.g. a second tunnel: ["parrot.example.com"]. Loopback is
# always allowed; a request whose Host is none of these is rejected before
# anything else runs, which protects against DNS rebinding.
allowed_hosts = []

# Hosts whose apps may ask to sign in. Parrot fetches the app's description from
# there, so list only hosts you trust.
oauth_client_hosts = ["claude.ai", "claude.com"]

# Time limit of a tool, in seconds, counted from when it starts working.
tool_deadline_secs = 10

# Largest reply accepted from Herdr, in megabytes.
herdr_max_reply_mb = 8

# Folders where new workspaces, tabs and panes may start; everything in them is
# allowed too. Each is absolute, or starts with ~ for the home folder.
workspace_roots = ["~"]

# Folders inside those where nothing may start, nor in anything they hold.
workspace_denied = ["~/.ssh"]

# Most panes Herdr may hold before Parrot refuses to create another. Each one
# uses a terminal, and macOS has 511 for all programs together.
max_panes = 128
"#;

/// Settings from `config.toml` and `HERDR_PARROT_*`. Holds no secrets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// Address to listen on; must be loopback.
    pub listen: SocketAddr,
    /// Public base URL of the tunnel.
    #[serde(deserialize_with = "empty_as_none")]
    pub public_url: Option<String>,
    /// Hostnames accepted besides loopback and the host of `public_url`.
    pub allowed_hosts: Vec<String>,
    /// Hosts a client's metadata document may be on.
    pub oauth_client_hosts: Vec<String>,
    /// Time limit of a tool, counted from when it starts working.
    pub tool_deadline_secs: u64,
    /// Largest reply line accepted from Herdr, in megabytes.
    pub herdr_max_reply_mb: u32,
    /// Folders new workspaces, tabs and panes may start in.
    pub workspace_roots: Vec<String>,
    /// Folders inside `workspace_roots` they may not start in.
    pub workspace_denied: Vec<String>,
    /// Most panes Herdr may hold before no more are created.
    pub max_panes: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            listen: SocketAddr::from(([127, 0, 0, 1], 8787)),
            public_url: None,
            allowed_hosts: Vec::new(),
            oauth_client_hosts: vec!["claude.ai".into(), "claude.com".into()],
            tool_deadline_secs: 10,
            herdr_max_reply_mb: 8,
            workspace_roots: vec!["~".into()],
            workspace_denied: vec!["~/.ssh".into()],
            max_panes: 128,
        }
    }
}

/// `config.toml` ships with `public_url = ""` for the user to fill in.
fn empty_as_none<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    let value = Option::<String>::deserialize(deserializer)?;
    Ok(value.filter(|v| !v.trim().is_empty()))
}

impl Settings {
    /// The hostnames a tunnel may use: the host of `public_url` and every entry
    /// of `allowed_hosts`.
    ///
    /// # Errors
    ///
    /// When a value could never match a request's host.
    pub fn public_hosts(&self) -> Result<Vec<String>, ConfigError> {
        let mut hosts = Vec::new();
        if let Some(url) = &self.public_url {
            hosts.push(public_url_host(url).ok_or(ConfigError::PublicUrl)?);
        }
        check_hostnames("allowed_hosts", &self.allowed_hosts)?;
        hosts.extend_from_slice(&self.allowed_hosts);
        Ok(hosts)
    }

    /// `public_url` in the one form used to name this server in OAuth: lowercase,
    /// without a trailing slash or the default port.
    ///
    /// # Errors
    ///
    /// When `public_url` is not set or not a bare https origin.
    pub fn public_origin(&self) -> Result<String, ConfigError> {
        let url = self.public_url.as_ref().ok_or(ConfigError::NoPublicUrl)?;
        public_url_host(url)
            .and_then(|_| Url::parse(url).ok())
            .map(|url| url.origin().ascii_serialization())
            .ok_or(ConfigError::PublicUrl)
    }

    /// The limits of the tools that create things.
    ///
    /// # Errors
    ///
    /// When a folder is neither absolute nor in the home folder.
    pub fn workspace_policy(&self) -> Result<WorkspacePolicy, ConfigError> {
        let home = std::env::home_dir();
        let folders = |setting, entries: &[String]| {
            let expand = |entry: &String| {
                expand_home(entry, home.as_deref())
                    .filter(|path| path.is_absolute())
                    .ok_or_else(|| ConfigError::Folder(setting, entry.clone()))
            };
            entries.iter().map(expand).collect::<Result<Vec<_>, _>>()
        };
        Ok(WorkspacePolicy {
            roots: folders("workspace_roots", &self.workspace_roots)?,
            denied: folders("workspace_denied", &self.workspace_denied)?,
            max_panes: self.max_panes,
        })
    }

    fn validate(&self) -> Result<(), ConfigError> {
        if !self.listen.ip().is_loopback() {
            return Err(ConfigError::NotLoopback(self.listen));
        }
        // At zero the server would look healthy while every tool call failed.
        if self.tool_deadline_secs == 0 {
            return Err(ConfigError::ZeroLimit("tool_deadline_secs"));
        }
        if self.herdr_max_reply_mb == 0 {
            return Err(ConfigError::ZeroLimit("herdr_max_reply_mb"));
        }
        if self.max_panes == 0 {
            return Err(ConfigError::ZeroLimit("max_panes"));
        }
        // A folder that means nothing would leave a denied one open.
        self.workspace_policy()?;
        check_hostnames("oauth_client_hosts", &self.oauth_client_hosts)?;
        self.public_hosts().map(drop)
    }
}

/// Refuses entries of `setting` that could never match a host.
fn check_hostnames(setting: &'static str, hosts: &[String]) -> Result<(), ConfigError> {
    let is_bare = |host: &str| host.parse::<Authority>().is_ok_and(|a| a.host() == host);
    match hosts.iter().find(|host| !is_bare(host)) {
        Some(host) => Err(ConfigError::Hostname(setting, host.clone())),
        None => Ok(()),
    }
}

/// The host of an `https` URL that has nothing after its authority.
fn public_url_host(url: &str) -> Option<String> {
    // Uri drops the fragment silently, so it is ruled out first.
    if url.contains('#') {
        return None;
    }
    let uri: Uri = url.parse().ok()?;
    let authority = uri.authority()?;
    let bare = uri.path() == "/" && uri.query().is_none() && !authority.as_str().contains('@');
    (uri.scheme_str() == Some("https") && bare).then(|| authority.host().to_owned())
}

/// Why the configuration cannot be used.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// The user has no home folder to keep the configuration in.
    #[error("cannot find the home folder")]
    NoHome,
    /// The listen address could be reached from other machines.
    #[error("listen must be a loopback address, not {0}")]
    NotLoopback(SocketAddr),
    /// A limit of zero would fail every tool call.
    #[error("{0} must be at least 1")]
    ZeroLimit(&'static str),
    /// `public_url` is not a bare https origin.
    #[error("public_url must be https with a host and no path, like https://laptop.example.ts.net")]
    PublicUrl,
    /// Clients could not be told where to sign in.
    #[error("public_url is not set; put the tunnel's https address in config.toml")]
    NoPublicUrl,
    /// An entry of a list of hosts is not a plain hostname.
    #[error("{0} must hold plain hostnames without scheme, port or path, not {1:?}")]
    Hostname(&'static str, String),
    /// An entry of a list of folders is not a folder Parrot can find.
    #[error("{0} must hold absolute folders or ones starting with ~/, not {1:?}")]
    Folder(&'static str, String),
    /// `config.toml` or a `HERDR_PARROT_*` variable has a bad value.
    #[error("invalid settings: {0}")]
    Settings(Box<figment::Error>),
    /// The state files cannot be used.
    #[error(transparent)]
    State(#[from] StateError),
    /// A file operation failed.
    #[error("{}: {source}", .path.display())]
    Io {
        /// The file or folder concerned.
        path: PathBuf,
        /// What went wrong.
        source: io::Error,
    },
}

fn io_error(path: &Path) -> impl FnOnce(io::Error) -> ConfigError {
    let path = path.to_owned();
    move |source| ConfigError::Io { path, source }
}

/// The folder that holds `config.toml` and the state files.
#[derive(Debug, Clone)]
pub struct ConfigDir(PathBuf);

impl ConfigDir {
    /// `~/.config/herdr-parrot`.
    ///
    /// # Errors
    ///
    /// When there is no home folder.
    pub fn default_location() -> Result<Self, ConfigError> {
        let home = std::env::home_dir().filter(|h| !h.as_os_str().is_empty());
        Ok(Self(
            home.ok_or(ConfigError::NoHome)?
                .join(".config/herdr-parrot"),
        ))
    }

    /// The folder at `path`, which need not exist yet.
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self(path.into())
    }

    /// Where the folder is.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Creates the folder, a default `config.toml` if there is none, and new
    /// state files. With `force`, replaces the state, which signs every client
    /// out, and deletes what is left of the static token.
    ///
    /// # Errors
    ///
    /// When there is state already and `force` is false, when a server is using
    /// it, or when a file cannot be written.
    pub fn init(&self, force: bool) -> Result<(), ConfigError> {
        fs::create_dir_all(&self.0).map_err(io_error(&self.0))?;
        // Set explicitly: the folder may predate Parrot, and the umask applies
        // to a mode given at creation.
        fs::set_permissions(&self.0, fs::Permissions::from_mode(FOLDER_MODE))
            .map_err(io_error(&self.0))?;

        let config = self.0.join("config.toml");
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(CONFIG_MODE)
            .open(&config)
        {
            Ok(mut file) => {
                file.write_all(DEFAULT_CONFIG.as_bytes())
                    .map_err(io_error(&config))?;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(io_error(&config)(e)),
        }
        StateStore::open(&self.0)?.initialize(force)?;
        Ok(())
    }

    /// Loads the settings: defaults, then `config.toml`, then `HERDR_PARROT_*`.
    ///
    /// # Errors
    ///
    /// When a value has the wrong type or is not allowed.
    pub fn load_settings(&self) -> Result<Settings, ConfigError> {
        let settings: Settings = Figment::from(Serialized::defaults(Settings::default()))
            .merge(Toml::file(self.0.join("config.toml")))
            .merge(Env::prefixed("HERDR_PARROT_"))
            .extract()
            .map_err(|e| ConfigError::Settings(Box::new(e)))?;
        settings.validate()?;
        Ok(settings)
    }
}

/// Replaces `folder/name` with a file only its owner can reach, so that a
/// reader sees the old content or the new, never a mix.
///
/// # Errors
///
/// When the new content is not in place; the old one then still is.
pub(crate) fn write_private(folder: &Path, name: &str, content: &[u8]) -> io::Result<()> {
    let random = getrandom::u64().map_err(io::Error::other)?;
    let temporary = folder.join(format!(".{name}.{random:016x}"));
    // `create_new` fails on anything already at the path, links included, so a
    // planted link is never followed.
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(SECRET_MODE)
        .open(&temporary)?;
    let replaced = file
        .write_all(content)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&temporary, folder.join(name)));
    if let Err(e) = replaced {
        let _ = fs::remove_file(&temporary);
        return Err(e);
    }
    // The rename lives in the folder, so the folder must reach the disk too.
    // Some filesystems cannot sync a folder. The new content is already in
    // effect by now, so reporting a failure would be wrong.
    if let Err(error) = File::open(folder).and_then(|folder| folder.sync_all()) {
        tracing::warn!(
            %error,
            "{name} is in place, but a power failure right now could undo it"
        );
    }
    Ok(())
}
