//! The one format shared by every name Parrot gives to a workspace, tab, pane
//! or agent.

use crate::{herdr::is_workspace_id, speech};

/// The format as a regular expression: lowercase letters, digits, `-` and `_`,
/// starting with a letter, at most 32 characters.
///
/// It is Herdr's own rule for agent names, so any valid name also works as one.
pub const NAME: &str = "^[a-z][a-z0-9_-]{0,31}$";

const MAX_LEN: usize = 32;

/// Why a name cannot be used, worded for the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameError {
    /// It has no characters.
    Empty,
    /// It starts with something other than a lowercase letter.
    BadStart,
    /// A later character is not a lowercase letter, digit, `-` or `_`.
    BadCharacter,
    /// It has more than 32 characters.
    TooLong,
    /// It could be taken for the id of a workspace.
    LooksLikeId,
}

impl std::error::Error for NameError {}

impl NameError {
    /// Which rule it breaks, for the log.
    pub(crate) fn reason(self) -> &'static str {
        match self {
            Self::Empty => "empty name",
            Self::BadStart => "name starts badly",
            Self::BadCharacter => "bad character in name",
            Self::TooLong => "name too long",
            Self::LooksLikeId => "name like an id",
        }
    }
}

impl std::fmt::Display for NameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Empty | Self::BadStart | Self::BadCharacter | Self::TooLong => speech::NAME_RULE,
            Self::LooksLikeId => speech::NAME_LIKE_AN_ID,
        })
    }
}

/// Checks a new name for a tab, pane or agent against [`NAME`].
///
/// # Errors
///
/// The first rule the name breaks.
pub fn validate(name: &str) -> Result<(), NameError> {
    let first = name.chars().next().ok_or(NameError::Empty)?;
    if !first.is_ascii_lowercase() {
        return Err(NameError::BadStart);
    }
    if !name
        .chars()
        .all(|c| matches!(c, 'a'..='z' | '0'..='9' | '-' | '_'))
    {
        return Err(NameError::BadCharacter);
    }
    if name.len() > MAX_LEN {
        return Err(NameError::TooLong);
    }
    Ok(())
}

/// As [`validate`], and also refuses the shape of a workspace id.
///
/// Only workspaces need this: the ids of tabs and panes contain a `:`, which no
/// valid name does.
///
/// # Errors
///
/// The first rule the name breaks.
pub fn validate_workspace(name: &str) -> Result<(), NameError> {
    validate(name)?;
    if is_workspace_id(name) {
        return Err(NameError::LooksLikeId);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_follows_the_format() {
        let longest = "a".repeat(32);
        for name in ["a", "w1", "pergamini-logs", "a_1-", &longest] {
            assert_eq!(validate(name), Ok(()), "{name}");
        }
        let too_long = "a".repeat(33);
        for (name, error) in [
            ("", NameError::Empty),
            ("1a", NameError::BadStart),
            ("-a", NameError::BadStart),
            ("Front", NameError::BadStart),
            (" a", NameError::BadStart),
            ("ñu", NameError::BadStart),
            ("front end", NameError::BadCharacter),
            ("frontEnd", NameError::BadCharacter),
            ("a:t1", NameError::BadCharacter),
            ("año", NameError::BadCharacter),
            ("a\n", NameError::BadCharacter),
            (&too_long, NameError::TooLong),
        ] {
            assert_eq!(validate(name), Err(error), "{name:?}");
        }
    }

    #[test]
    fn a_workspace_name_cannot_look_like_a_workspace_id() {
        for name in ["w1", "w0", "w12"] {
            assert_eq!(validate_workspace(name), Err(NameError::LooksLikeId));
        }
        for name in ["w", "w1-api", "wa", "web", "x1"] {
            assert_eq!(validate_workspace(name), Ok(()), "{name}");
        }
        assert_eq!(validate_workspace("W1"), Err(NameError::BadStart));
    }

    #[test]
    fn a_refused_name_is_explained_in_words() {
        assert_eq!(
            NameError::BadCharacter.to_string(),
            "Names use lowercase letters, digits, hyphens and underscores, start with a letter, \
             and have at most 32 characters, like pergamini-logs."
        );
        assert_eq!(
            NameError::LooksLikeId.to_string(),
            "That name looks like a workspace id; pick another, like w1-api."
        );
    }
}
