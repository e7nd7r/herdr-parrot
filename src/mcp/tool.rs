//! Running a tool: its deadline, its log line and the wording of its outcome.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use rmcp::model::{CallToolResult, ContentBlock};
use serde::{Serialize, de::DeserializeOwned};
use tokio::time::timeout;

use super::resolve::Unresolved;
use crate::{
    herdr::{HerdrClient, HerdrError, HerdrInfo, Snapshot},
    speech,
};

/// Why a tool did not succeed.
#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    /// A Herdr call failed.
    #[error(transparent)]
    Herdr(#[from] HerdrError),
    /// The tool refused, in a sentence ready to say.
    ///
    /// Definite: nothing more was or will be sent for this call. A tool that
    /// refuses after a command went out must account for it in the sentence,
    /// because the runner then never says that something was sent.
    #[error("{0}")]
    Refused(String),
}

impl From<Unresolved> for ToolError {
    fn from(unresolved: Unresolved) -> Self {
        Self::Refused(unresolved.to_string())
    }
}

/// Runs tools against one Herdr.
///
/// A handler keeps this instead of a [`HerdrClient`], so [`run`](Self::run) and
/// [`run_with_deadline`](Self::run_with_deadline) are the only ways its tools
/// can reach Herdr.
#[derive(Debug, Clone)]
pub struct ToolRunner {
    herdr: HerdrClient,
    deadline: Duration,
}

/// Herdr as seen by one run of one tool.
///
/// Only [`ToolRunner`] creates it, and only it can send commands. A
/// command sent any other way could go out without the runner knowing, and be
/// reported as failed when its outcome is unknown:
///
/// ```compile_fail,E0599
/// # use herdr_parrot::herdr::{HerdrClient, HerdrError};
/// # async fn f(herdr: HerdrClient) -> Result<(), HerdrError> {
/// herdr.command::<_, ()>("agent.prompt", ()).await
/// # }
/// ```
///
/// The same request is fine as a tool's body:
///
/// ```
/// # use herdr_parrot::{herdr::HerdrError, mcp::ToolHerdr};
/// # async fn f(herdr: ToolHerdr) -> Result<(), HerdrError> {
/// herdr.command::<_, ()>("agent.prompt", ()).await
/// # }
/// ```
#[derive(Debug)]
pub struct ToolHerdr {
    client: HerdrClient,
    command_started: Arc<AtomicBool>,
}

impl ToolHerdr {
    /// Asks Herdr for its version and protocol.
    ///
    /// # Errors
    ///
    /// As for [`HerdrClient::call`].
    pub async fn ping(&self) -> Result<HerdrInfo, HerdrError> {
        self.client.ping().await
    }

    /// Asks Herdr for everything open right now.
    ///
    /// # Errors
    ///
    /// As for [`HerdrClient::call`].
    pub async fn snapshot(&self) -> Result<Snapshot, HerdrError> {
        self.client.snapshot().await
    }

    /// Sends a read-only request; see [`HerdrClient::call`].
    ///
    /// Use [`command`](Self::command) for a request that changes something.
    ///
    /// # Errors
    ///
    /// As for [`HerdrClient::call`].
    pub async fn call<P: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        params: P,
    ) -> Result<R, HerdrError> {
        self.client.call(method, params).await
    }

    /// Sends a request that changes something in Herdr.
    ///
    /// It remembers that the request started to go out, so that the runner can
    /// tell "failed" from "sent, outcome unknown".
    ///
    /// # Errors
    ///
    /// As for [`HerdrClient::call`].
    pub async fn command<P: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        params: P,
    ) -> Result<R, HerdrError> {
        let mark = || self.command_started.store(true, Ordering::Relaxed);
        self.client.request(method, params, mark).await
    }
}

impl ToolRunner {
    /// Runs tools against `herdr`, each within `deadline`.
    #[must_use]
    pub fn new(herdr: HerdrClient, deadline: Duration) -> Self {
        Self { herdr, deadline }
    }

    /// Runs one tool within the usual deadline, logs its outcome and words the
    /// result.
    ///
    /// Once a command may have reached Herdr, an unknown outcome is reported as
    /// unconfirmed instead of failed, so that nobody retries and does it twice.
    pub async fn run<F>(
        &self,
        name: &'static str,
        body: impl FnOnce(ToolHerdr) -> F,
    ) -> CallToolResult
    where
        F: Future<Output = Result<String, ToolError>>,
    {
        self.run_with_deadline(name, self.deadline, body).await
    }

    /// As [`run`](Self::run), within this tool's own `deadline`.
    pub async fn run_with_deadline<F>(
        &self,
        name: &'static str,
        deadline: Duration,
        body: impl FnOnce(ToolHerdr) -> F,
    ) -> CallToolResult
    where
        F: Future<Output = Result<String, ToolError>>,
    {
        let started = Instant::now();
        // New for every run, so one tool's command never colours another's outcome.
        let command_started = Arc::new(AtomicBool::new(false));
        let herdr = ToolHerdr {
            client: self.herdr.clone(),
            command_started: Arc::clone(&command_started),
        };
        let result = timeout(deadline, body(herdr)).await;
        let command_started = command_started.load(Ordering::Relaxed);

        let say = |sentence: &str| vec![ContentBlock::text(sentence)];
        let unconfirmed = || {
            let result = CallToolResult::success(say(speech::UNCONFIRMED));
            ("unconfirmed", result)
        };
        let (outcome, reply) = match result {
            Ok(Ok(sentence)) => ("ok", CallToolResult::success(say(&sentence))),
            Ok(Err(ToolError::Refused(sentence))) => {
                ("refused", CallToolResult::error(say(&sentence)))
            }
            Ok(Err(ToolError::Herdr(error))) => {
                tracing::warn!(tool = name, %error, "Herdr call failed");
                let is_definite = match error {
                    HerdrError::NotRunning
                    | HerdrError::Remote { .. }
                    | HerdrError::UnsupportedProtocol { .. } => true,
                    HerdrError::Timeout | HerdrError::Io(_) | HerdrError::Malformed(_) => false,
                };
                if command_started && !is_definite {
                    unconfirmed()
                } else {
                    ("error", error.into())
                }
            }
            Err(_) if command_started => unconfirmed(),
            Err(_) => ("deadline", CallToolResult::error(say(speech::TOO_LONG))),
        };
        tracing::info!(
            tool = name,
            outcome,
            duration_ms = started.elapsed().as_millis(),
            "tool call"
        );
        reply
    }
}
