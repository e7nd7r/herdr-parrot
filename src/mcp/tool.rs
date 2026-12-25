//! Running a tool: its deadline, its log line and the wording of its outcome.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use rmcp::model::{CallToolResult, ContentBlock};
use serde::{Serialize, de::DeserializeOwned};
use tokio::{
    sync::Mutex,
    time::{Instant, error::Elapsed, timeout},
};

use super::resolve::Unresolved;
use crate::{
    herdr::{HerdrClient, HerdrError, HerdrInfo, ProcessInfo, Snapshot},
    names::NameError,
    speech,
};

/// Longest a call waits for its turn to change something.
const TURN_LIMIT: Duration = Duration::from_secs(10);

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
    #[error("{sentence}")]
    Refused {
        /// Why, in a few words for the log. The sentence stays out of it: it can
        /// repeat text from outside.
        reason: &'static str,
        /// What the user hears.
        sentence: String,
    },
}

impl ToolError {
    /// A [`Refused`](Self::Refused).
    pub fn refused(reason: &'static str, sentence: impl Into<String>) -> Self {
        Self::Refused {
            reason,
            sentence: sentence.into(),
        }
    }
}

impl From<Unresolved> for ToolError {
    fn from(unresolved: Unresolved) -> Self {
        Self::refused(unresolved.reason(), unresolved.to_string())
    }
}

impl From<NameError> for ToolError {
    fn from(error: NameError) -> Self {
        Self::refused(error.reason(), error.to_string())
    }
}

/// What a tool that succeeded has to say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Done {
    /// Everything that was asked for was done.
    Full(String),
    /// Something was made or changed, but not all of it. A success to the
    /// client, which must not try again; the log tells it apart.
    Partial(String),
}

impl From<String> for Done {
    fn from(sentence: String) -> Self {
        Self::Full(sentence)
    }
}

/// One call of one tool, with its inputs.
pub trait Tool: Send {
    /// The name in the log.
    const NAME: &'static str;

    /// Whether no other such tool may run meanwhile. Needed when a change relies
    /// on what a snapshot showed, such as a free name: another call could
    /// invalidate it in between.
    const ONE_AT_A_TIME: bool = false;

    /// The inputs once checked.
    type Request: Send;

    /// Longest this call may take, not counting the wait for its turn. `usual`
    /// is the configured limit; a tool overrides this when its Herdr calls can
    /// add up to more, because running out of time after a command loses what
    /// the command did.
    fn deadline(&self, usual: Duration) -> Duration {
        usual
    }

    /// Checks everything that can be checked on the inputs alone. It comes
    /// before anything else, so a call with a bad input does nothing at all.
    ///
    /// # Errors
    ///
    /// A refusal, for the first thing wrong.
    fn check(&self) -> Result<Self::Request, ToolError>;

    /// Does what was asked for, after the checks that need Herdr or the disk.
    fn run(
        self,
        request: Self::Request,
        herdr: ToolHerdr,
    ) -> impl Future<Output = Result<Done, ToolError>> + Send;
}

/// Runs tools against one Herdr.
///
/// A handler keeps this instead of a [`HerdrClient`], so [`run`](Self::run) is
/// the only way its tools can reach Herdr.
#[derive(Debug, Clone)]
pub struct ToolRunner {
    herdr: HerdrClient,
    deadline: Duration,
    /// Held by the one call that is changing something; clones share it.
    changing: Arc<Mutex<()>>,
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

    /// Asks Herdr what runs in the pane with this id.
    ///
    /// # Errors
    ///
    /// As for [`HerdrClient::call`].
    pub async fn process_info(&self, pane_id: &str) -> Result<ProcessInfo, HerdrError> {
        self.client.process_info(pane_id).await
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
        let sent = self.command_or_failure(method, params).await;
        sent.map_err(|failed| failed.error)
    }

    /// As [`command`](Self::command), for a tool that goes on after a failure
    /// and has to say what became of this one command.
    pub(super) async fn command_or_failure<P: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        params: P,
    ) -> Result<R, FailedCommand> {
        let started = AtomicBool::new(false);
        let mark = || {
            started.store(true, Ordering::Relaxed);
            self.command_started.store(true, Ordering::Relaxed);
        };
        let reply = self.client.request(method, params, mark).await;
        reply.map_err(|error| FailedCommand {
            may_have_worked: started.load(Ordering::Relaxed) && !error.is_definite(),
            error,
        })
    }
}

/// A command that failed.
#[derive(Debug)]
pub(super) struct FailedCommand {
    pub(super) error: HerdrError,
    /// Whether Herdr may have carried it out all the same. Never when the
    /// connection failed before anything was written.
    pub(super) may_have_worked: bool,
}

impl ToolRunner {
    /// Runs tools against `herdr`, each within `deadline` unless it has its own.
    #[must_use]
    pub fn new(herdr: HerdrClient, deadline: Duration) -> Self {
        Self {
            herdr,
            deadline,
            changing: Arc::default(),
        }
    }

    /// Runs one tool within its deadline, logs its outcome and words the result.
    ///
    /// Once a command may have reached Herdr, an unknown outcome is reported as
    /// unconfirmed instead of failed, so that nobody retries and does it twice.
    pub async fn run<T: Tool>(&self, tool: T) -> CallToolResult {
        let name = T::NAME;
        let deadline = tool.deadline(self.deadline);
        let started = Instant::now();
        // New for every run, so one tool's command never colours another's outcome.
        let command_started = Arc::new(AtomicBool::new(false));
        let herdr = ToolHerdr {
            client: self.herdr.clone(),
            command_started: Arc::clone(&command_started),
        };
        let mut waited = None;
        let result = match tool.check() {
            Ok(request) if T::ONE_AT_A_TIME => {
                let work = tool.run(request, herdr);
                let (wait, result) = self.alone(deadline, work).await;
                waited = Some(wait);
                result
            }
            Ok(request) => timeout(deadline, tool.run(request, herdr)).await,
            Err(refusal) => Ok(Err(refusal)),
        };
        let command_started = command_started.load(Ordering::Relaxed);

        let say = |sentence: &str| vec![ContentBlock::text(sentence)];
        let unconfirmed = || {
            let result = CallToolResult::success(say(speech::UNCONFIRMED));
            ("unconfirmed", result)
        };
        let mut refused_because = None;
        let (outcome, reply) = match result {
            Ok(Ok(Done::Full(sentence))) => ("ok", CallToolResult::success(say(&sentence))),
            Ok(Ok(Done::Partial(sentence))) => ("partial", CallToolResult::success(say(&sentence))),
            Ok(Err(ToolError::Refused { reason, sentence })) => {
                refused_because = Some(reason);
                ("refused", CallToolResult::error(say(&sentence)))
            }
            Ok(Err(ToolError::Herdr(error))) => {
                tracing::warn!(tool = name, %error, "Herdr call failed");
                if command_started && !error.is_definite() {
                    unconfirmed()
                } else {
                    ("error", error.into())
                }
            }
            Err(_) if command_started => unconfirmed(),
            Err(_) => ("deadline", CallToolResult::error(say(speech::TOO_LONG))),
        };
        // Apart from each other, a slow Herdr is not mistaken for a long wait.
        let worked = started.elapsed().saturating_sub(waited.unwrap_or_default());
        tracing::info!(
            tool = name,
            outcome,
            reason = refused_because,
            waited_ms = waited.map(|waited| waited.as_millis()),
            duration_ms = worked.as_millis(),
            "tool call"
        );
        reply
    }

    /// Runs `work` within `deadline` while no other call is in here, so what it
    /// checks still holds when it acts on it. Also returns how long the wait for
    /// that was.
    ///
    /// The lock is taken and released here and never handed out. It is not
    /// reentrant: `work` waiting for it would wait for itself.
    async fn alone(
        &self,
        deadline: Duration,
        work: impl Future<Output = Result<Done, ToolError>>,
    ) -> (Duration, Result<Result<Done, ToolError>, Elapsed>) {
        let started = Instant::now();
        let turn = timeout(TURN_LIMIT, self.changing.lock()).await;
        let waited = started.elapsed();
        let Ok(_turn) = turn else {
            let busy = ToolError::refused("busy", speech::BUSY);
            return (waited, Ok(Err(busy)));
        };
        // The deadline starts only now: a long wait would otherwise leave too
        // little time, and cut the call off half-way through a change.
        (waited, timeout(deadline, work).await)
    }
}
