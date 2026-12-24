//! Spoken wording for everything that can go wrong in a tool.
//!
//! Tool results are read aloud, so each failure is one short sentence without
//! ids, paths or JSON. The details belong in the log.

use rmcp::model::{CallToolResult, ContentBlock};

use crate::herdr::{HerdrError, MIN_PROTOCOL};

/// A read-only tool ran out of time.
pub(crate) const TOO_LONG: &str = "That took too long, so I stopped waiting.";

/// A request that changes something went out, but its outcome is unknown.
pub(crate) const UNCONFIRMED: &str = "I sent it, but I don't have a confirmation yet.";

/// `list` was given a tab without the workspace it is in.
pub(crate) const WHICH_WORKSPACE_FOR_TAB: &str = "Which workspace is that tab in?";

/// Something that can be said to the user in one sentence.
pub trait Spoken {
    /// The sentence.
    fn spoken(&self) -> String;
}

impl Spoken for HerdrError {
    fn spoken(&self) -> String {
        match self {
            Self::NotRunning => "Herdr isn't running on the laptop.".into(),
            Self::Io(_) => "Parrot couldn't talk to Herdr.".into(),
            Self::Timeout => "Herdr didn't answer in time.".into(),
            Self::Malformed(_) => "Herdr sent an answer Parrot couldn't read.".into(),
            Self::Remote { .. } => "Herdr refused that request.".into(),
            Self::UnsupportedProtocol { found } => format!(
                "This Herdr is too old; Parrot needs protocol {MIN_PROTOCOL} or newer and found \
                 {found}."
            ),
        }
    }
}

/// A tool error rather than a protocol error: the assistant can read it out,
/// while a protocol error looks like a broken server.
impl From<HerdrError> for CallToolResult {
    fn from(error: HerdrError) -> Self {
        Self::error(vec![ContentBlock::text(error.spoken())])
    }
}
