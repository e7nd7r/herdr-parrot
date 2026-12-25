//! Command line: `serve`, `init` and `auth`.

use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};

use crate::{
    config::ConfigDir,
    control::{self, Command as Control},
    http,
    oauth::state::{StateError, StateStore, require_initialized},
};

/// Remote MCP endpoint for the agents running in Herdr.
#[derive(Debug, Parser)]
#[command(version)]
pub struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the server.
    Serve {
        /// Write the log to this file instead of stderr. It is set aside at
        /// 10 MB, and the last 4 files set aside are kept.
        #[arg(long, value_name = "PATH")]
        log_file: Option<PathBuf>,
    },
    /// Create the configuration folder and its files.
    Init {
        /// Replace existing keys and tokens; every client must sign in again.
        #[arg(long)]
        force: bool,
    },
    /// Let clients in, or lock them all out.
    #[command(subcommand)]
    Auth(Auth),
}

#[derive(Debug, Subcommand)]
enum Auth {
    /// Print a code that approves one sign-in.
    Code,
    /// Sign every client out at once.
    Revoke,
}

impl Cli {
    /// The file the log goes to, if not to stderr.
    #[must_use]
    pub fn log_file(&self) -> Option<&Path> {
        match &self.command {
            Command::Serve { log_file } => log_file.as_deref(),
            _ => None,
        }
    }

    /// Runs the chosen command.
    ///
    /// # Errors
    ///
    /// When the command fails or panics; the message is ready to show to the
    /// user.
    pub async fn run(self) -> anyhow::Result<()> {
        without_unwinding(self.run_command()).await
    }

    async fn run_command(self) -> anyhow::Result<()> {
        let config = ConfigDir::default_location()?;
        match self.command {
            Command::Serve { .. } => http::serve(config).await?,
            Command::Init { force } => {
                config.init(force)?;
                println!("Ready: {}", config.path().display());
                println!("Set public_url in config.toml, then run `herdr-parrot serve`.");
            }
            Command::Auth(Auth::Code) => {
                println!(
                    "{}",
                    control::request(config.path(), Control::SignInCode).await?
                );
                // Not on stdout, so that the code alone can be piped or copied.
                eprintln!("Type it on the sign-in page. It works once, for 5 minutes.");
            }
            Command::Auth(Auth::Revoke) => {
                revoke(&config).await?;
                println!("Every client is signed out.");
            }
        }
        Ok(())
    }
}

/// Turns a panic in `work` into an error, so that the process still ends through
/// `main`, with its exit code and its last log line. The panic hook has logged
/// the panic itself by then.
async fn without_unwinding(
    work: impl Future<Output = anyhow::Result<()>> + Send + 'static,
) -> anyhow::Result<()> {
    match tokio::spawn(work).await {
        Ok(outcome) => outcome,
        Err(error) => Err(anyhow::anyhow!("stopped by a failure in Parrot: {error}")),
    }
}

/// A running server is the only writer of the state, so it is asked to do it.
/// Holding the lock proves that there is none.
async fn revoke(config: &ConfigDir) -> anyhow::Result<()> {
    require_initialized(config.path())?;
    match StateStore::open(config.path()) {
        Ok(store) => store.revoke_all()?,
        Err(StateError::Locked) => {
            control::request(config.path(), Control::Revoke).await?;
        }
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_panic_becomes_an_error() {
        let outcome = without_unwinding(async { panic!("expected by the test") }).await;
        let error = outcome.unwrap_err().to_string();
        assert!(
            error.starts_with("stopped by a failure in Parrot"),
            "{error}"
        );
        assert!(without_unwinding(async { Ok(()) }).await.is_ok());
    }
}
