//! Reading a tool's inputs.
//!
//! A value that serde refuses becomes a protocol error, which looks like a
//! broken server and is never read out. So every input is accepted as it comes
//! and checked here, where a bad one is refused in words. The schema still tells
//! clients what each input should be.

use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;

use crate::{mcp::ToolError, speech};

/// One input as the client sent it. Missing and null are the same.
#[derive(Debug, Default, Deserialize)]
#[serde(transparent)]
pub(super) struct Raw(Option<Value>);

impl Raw {
    pub(super) fn is_given(&self) -> bool {
        self.0.is_some()
    }

    /// The input as text; `name` is what the user would call it.
    pub(super) fn text(&self, name: &str) -> Result<Option<&str>, ToolError> {
        match &self.0 {
            None => Ok(None),
            Some(Value::String(text)) => Ok(Some(text)),
            Some(_) => Err(ToolError::refused("not text", speech::not_text(name))),
        }
    }

    /// As [`text`](Self::text), for an input the tool cannot do without.
    pub(super) fn needed_text(&self, name: &str) -> Result<&str, ToolError> {
        self.text(name)?
            .ok_or_else(|| ToolError::refused("missing input", speech::needed(name)))
    }

    /// The input as a `T`, or a refusal in the words of `otherwise`, which says
    /// what it can be.
    pub(super) fn one_of<T: DeserializeOwned>(
        &self,
        otherwise: &str,
    ) -> Result<Option<T>, ToolError> {
        self.0
            .as_ref()
            .map(|value| {
                T::deserialize(value).map_err(|_| ToolError::refused("bad value", otherwise))
            })
            .transpose()
    }

    /// Whether the input is exactly this text.
    pub(super) fn is(&self, text: &str) -> bool {
        self.0.as_ref().is_some_and(|value| value == text)
    }
}

/// The workspace to act in. There is no fallback to the focused one: the user
/// may not be able to see which one that is.
pub(super) fn which_workspace(input: &Raw) -> Result<&str, ToolError> {
    input
        .text("workspace")?
        .ok_or_else(|| ToolError::refused("missing input", speech::WHICH_WORKSPACE))
}

/// Refuses a workspace to act in when the target is itself a workspace.
pub(super) fn no_workspace(input: &Raw) -> Result<(), ToolError> {
    if input.is_given() {
        return Err(ToolError::refused(
            "input of another kind",
            speech::WORKSPACE_IN_WORKSPACE,
        ));
    }
    Ok(())
}
