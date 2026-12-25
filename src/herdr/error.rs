//! What can go wrong when talking to Herdr.

/// A failed Herdr call.
///
/// The messages go to the log, so `Malformed` must never quote a reply: replies
/// can carry pane text.
#[derive(Debug, thiserror::Error)]
pub enum HerdrError {
    /// Nothing listens on the socket: it is absent, or it refused the connection.
    #[error("Herdr is not running")]
    NotRunning,
    /// Any other I/O failure, such as a permission error or a reset connection.
    #[error("I/O error talking to Herdr: {0}")]
    Io(#[source] std::io::Error),
    /// No complete reply arrived in time.
    #[error("Herdr did not answer in time")]
    Timeout,
    /// The reply was not what the protocol promises; the text says how.
    #[error("malformed reply from Herdr: {0}")]
    Malformed(String),
    /// Herdr answered with an error.
    #[error("Herdr returned error {code}: {message}")]
    Remote {
        /// Herdr's machine-readable error code.
        code: String,
        /// Herdr's description of the error.
        message: String,
    },
    /// Herdr speaks a protocol older than Parrot supports.
    #[error("Herdr speaks unsupported protocol {found}")]
    UnsupportedProtocol {
        /// The protocol Herdr reported.
        found: u32,
    },
}

impl HerdrError {
    /// Whether Herdr certainly did not carry out the request. After any other
    /// error a request that changes something may still have taken effect.
    pub(crate) fn is_definite(&self) -> bool {
        match self {
            Self::NotRunning | Self::Remote { .. } | Self::UnsupportedProtocol { .. } => true,
            Self::Timeout | Self::Io(_) | Self::Malformed(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_error_that_rules_out_any_effect_is_definite() {
        for (error, definite) in [
            // Nothing was sent.
            (HerdrError::NotRunning, true),
            (HerdrError::UnsupportedProtocol { found: 16 }, true),
            // Herdr said no.
            (
                HerdrError::Remote {
                    code: "x".into(),
                    message: "y".into(),
                },
                true,
            ),
            // The request may have arrived, and only its answer been lost.
            (HerdrError::Timeout, false),
            (
                HerdrError::Io(std::io::ErrorKind::ConnectionReset.into()),
                false,
            ),
            (HerdrError::Malformed("cut short".into()), false),
        ] {
            assert_eq!(error.is_definite(), definite, "{error:?}");
        }
    }
}
