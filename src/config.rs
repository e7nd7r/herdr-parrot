//! Parrot's configuration folder: `config.toml` for settings and `credentials`
//! for the token.
//!
//! The two are kept apart so that the settings can be versioned with a user's
//! dotfiles, and the token never passes through the settings loader, where an
//! environment variable could override it or a dump could show it.

use std::{
    fmt::{self, Write as _},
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
use serde::{Deserialize, Deserializer, Serialize};
use subtle::ConstantTimeEq;

const FOLDER_MODE: u32 = 0o700;
const CREDENTIALS_MODE: u32 = 0o600;
const CONFIG_MODE: u32 = 0o644;

/// The file `init` writes. It must parse to `Settings::default()`.
const DEFAULT_CONFIG: &str = r#"# Address Parrot listens on. Must be a loopback address.
listen = "127.0.0.1:8787"

# Public base URL of the tunnel, https only, e.g. "https://laptop.example.ts.net".
public_url = ""

# Extra hostnames, e.g. a second tunnel: ["parrot.example.com"]. Loopback is
# always allowed; a request whose Host is none of these is rejected before
# anything else runs, which protects against DNS rebinding.
allowed_hosts = []

# Longest a tool may take, in seconds.
tool_deadline_secs = 10

# Largest reply accepted from Herdr, in megabytes.
herdr_max_reply_mb = 8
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
    /// Longest a tool may take, unless it sets its own limit.
    pub tool_deadline_secs: u64,
    /// Largest reply line accepted from Herdr, in megabytes.
    pub herdr_max_reply_mb: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            listen: SocketAddr::from(([127, 0, 0, 1], 8787)),
            public_url: None,
            allowed_hosts: Vec::new(),
            tool_deadline_secs: 10,
            herdr_max_reply_mb: 8,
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
        for host in &self.allowed_hosts {
            let is_bare = host.parse::<Authority>().is_ok_and(|a| a.host() == host);
            if !is_bare {
                return Err(ConfigError::AllowedHost(host.clone()));
            }
            hosts.push(host.clone());
        }
        Ok(hosts)
    }

    /// Problems worth a warning at startup but not a refusal.
    #[must_use]
    pub fn warnings(&self) -> Vec<&'static str> {
        let mut warnings = Vec::new();
        if self.public_url.is_none() && self.allowed_hosts.is_empty() {
            warnings.push(
                "neither public_url nor allowed_hosts is set: \
                 every request through a tunnel will be rejected",
            );
        }
        warnings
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
        self.public_hosts().map(drop)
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

/// The bearer token. Never empty, and never shown by `Debug`.
#[derive(Clone)]
pub struct Token(String);

impl Token {
    /// 32 random bytes from the operating system, as lowercase hex.
    fn generate() -> Result<Self, ConfigError> {
        random_hex::<32>().map(Self)
    }

    /// Whether `presented` is this token, in time that does not depend on how
    /// much of it matches.
    #[must_use]
    pub fn matches(&self, presented: &[u8]) -> bool {
        self.0.as_bytes().ct_eq(presented).into()
    }

    /// The token itself, to show to the user who created it.
    #[must_use]
    pub fn reveal(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(..)")
    }
}

/// The on-disk form of `credentials`.
#[derive(Deserialize)]
struct Credentials {
    token: String,
}

/// Why the configuration cannot be used. Messages never quote `credentials`.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// The user has no home folder to keep the configuration in.
    #[error("cannot find the home folder")]
    NoHome,
    /// `init` found an existing token.
    #[error("{} already exists; use `herdr-parrot rotate-token` to replace the token", .0.display())]
    AlreadyInitialized(PathBuf),
    /// There is no token yet.
    #[error("{} does not exist; run `herdr-parrot init`", .0.display())]
    MissingCredentials(PathBuf),
    /// The token is empty or only whitespace.
    #[error("{} holds an empty token; run `herdr-parrot rotate-token`", .0.display())]
    EmptyToken(PathBuf),
    /// `credentials` is not in the expected format.
    #[error("credentials file {} is not valid; run `herdr-parrot rotate-token`", .0.display())]
    InvalidCredentials(PathBuf),
    /// Group or others can reach `credentials`.
    #[error("{0} is open to other users (mode {1:04o}); run `chmod 600 {0}`")]
    LooseCredentials(String, u32),
    /// The folder is not private to its owner.
    #[error("{0} must have mode 0700, not {1:04o}; run `chmod 700 {0}`")]
    FolderMode(String, u32),
    /// The listen address could be reached from other machines.
    #[error("listen must be a loopback address, not {0}")]
    NotLoopback(SocketAddr),
    /// A limit of zero would fail every tool call.
    #[error("{0} must be at least 1")]
    ZeroLimit(&'static str),
    /// `public_url` is not a bare https origin.
    #[error("public_url must be https with a host and no path, like https://laptop.example.ts.net")]
    PublicUrl,
    /// An `allowed_hosts` entry is not a plain hostname.
    #[error("allowed_hosts must hold plain hostnames without scheme, port or path, not {0:?}")]
    AllowedHost(String),
    /// `config.toml` or a `HERDR_PARROT_*` variable has a bad value.
    #[error("invalid settings: {0}")]
    Settings(Box<figment::Error>),
    /// The operating system gave no random bytes.
    #[error("cannot generate random bytes: {0}")]
    Random(getrandom::Error),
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

/// The folder that holds `config.toml` and `credentials`.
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

    fn credentials(&self) -> PathBuf {
        self.0.join("credentials")
    }

    /// Creates the folder, a default `config.toml` if there is none, and
    /// `credentials` with a new token.
    ///
    /// # Errors
    ///
    /// When `credentials` already exists, or a file cannot be written.
    pub fn init(&self) -> Result<Token, ConfigError> {
        let credentials = self.credentials();
        // Not `exists()`, which reports a dangling link as absent.
        if credentials.symlink_metadata().is_ok() {
            return Err(ConfigError::AlreadyInitialized(credentials));
        }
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
        self.write_new_token()
    }

    /// Replaces the token; the old one stops working at once.
    ///
    /// # Errors
    ///
    /// When there is no `credentials` yet, or it cannot be replaced.
    pub fn rotate_token(&self) -> Result<Token, ConfigError> {
        let credentials = self.credentials();
        if credentials.symlink_metadata().is_err() {
            return Err(ConfigError::MissingCredentials(credentials));
        }
        self.write_new_token()
    }

    fn write_new_token(&self) -> Result<Token, ConfigError> {
        let token = Token::generate()?;
        // The token is hex, so it needs no escaping inside a TOML string.
        let content = format!(
            "# Secret: never commit or share this file.\ntoken = \"{}\"\n",
            token.reveal()
        );
        self.write_credentials(content.as_bytes())?;
        Ok(token)
    }

    /// Writes `credentials` so that a reader sees the old content or the new,
    /// never a mix, and never with looser permissions.
    fn write_credentials(&self, content: &[u8]) -> Result<(), ConfigError> {
        let target = self.credentials();
        let temporary = self.0.join(format!(".credentials.{}", random_hex::<8>()?));
        // `create_new` fails on anything already at the path, links included,
        // so a planted link is never followed.
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(CREDENTIALS_MODE)
            .open(&temporary)
            .map_err(io_error(&temporary))?;
        let replaced = file
            .write_all(content)
            .and_then(|()| file.sync_all())
            .and_then(|()| fs::rename(&temporary, &target));
        if let Err(e) = replaced {
            let _ = fs::remove_file(&temporary);
            return Err(io_error(&target)(e));
        }
        // The rename lives in the folder, so the folder must reach the disk too.
        // Some filesystems cannot sync a folder. The old token is already gone
        // by now, so failing here would keep the new one from the user.
        if let Err(error) = File::open(&self.0).and_then(|folder| folder.sync_all()) {
            tracing::warn!(
                %error,
                "the new token is in place, but a power failure right now could undo it"
            );
        }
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

    /// Checks that only the owner can reach the token and that there is one.
    ///
    /// # Errors
    ///
    /// When permissions are loose, or `credentials` is missing or unusable.
    pub fn check_credentials(&self) -> Result<(), ConfigError> {
        let path = self.credentials();
        let mode_of = |path: &Path| match fs::metadata(path) {
            Ok(metadata) => Ok(metadata.permissions().mode() & 0o777),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                Err(ConfigError::MissingCredentials(self.credentials()))
            }
            Err(e) => Err(io_error(path)(e)),
        };
        let folder_mode = mode_of(&self.0)?;
        if folder_mode != FOLDER_MODE {
            return Err(ConfigError::FolderMode(
                self.0.display().to_string(),
                folder_mode,
            ));
        }
        let mode = mode_of(&path)?;
        if mode & 0o077 != 0 {
            return Err(ConfigError::LooseCredentials(
                path.display().to_string(),
                mode,
            ));
        }
        let content = fs::read_to_string(&path).map_err(io_error(&path))?;
        parse_token(&content, &path).map(drop)
    }

    /// Reads the current token without blocking the runtime.
    ///
    /// # Errors
    ///
    /// When `credentials` cannot be read or holds no usable token.
    pub async fn read_token(&self) -> Result<Token, ConfigError> {
        let path = self.credentials();
        let content = tokio::fs::read_to_string(&path)
            .await
            .map_err(io_error(&path))?;
        parse_token(&content, &path)
    }
}

fn parse_token(content: &str, path: &Path) -> Result<Token, ConfigError> {
    // The parser's error quotes the offending line, which may hold the token.
    let Ok(Credentials { token }) = toml::from_str(content) else {
        return Err(ConfigError::InvalidCredentials(path.to_owned()));
    };
    let token = token.trim();
    if token.is_empty() {
        return Err(ConfigError::EmptyToken(path.to_owned()));
    }
    Ok(Token(token.to_owned()))
}

fn random_hex<const BYTES: usize>() -> Result<String, ConfigError> {
    let mut bytes = [0; BYTES];
    getrandom::fill(&mut bytes).map_err(ConfigError::Random)?;
    let mut hex = String::with_capacity(BYTES * 2);
    for byte in bytes {
        write!(hex, "{byte:02x}").expect("writing to a String cannot fail");
    }
    Ok(hex)
}
