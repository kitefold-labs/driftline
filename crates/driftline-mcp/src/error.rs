//! What a failed call to `driftline-cli serve` looks like to the rest of the crate.

use std::fmt;
use std::time::Duration;

use connectrpc::ErrorCode;

/// A Connect error from `serve`: the code, the server's message, and the `retry-after`
/// response header if the error carried one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendError {
    /// The Connect error code.
    pub code: ErrorCode,
    /// The server's message, or what the client library said when no server answered.
    pub message: String,
    /// The `retry-after` header value, as received, in seconds.
    pub retry_after: Option<String>,
}

impl BackendError {
    /// An error without a retry hint.
    #[must_use]
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            retry_after: None,
        }
    }

    /// The same error carrying a `retry-after` value.
    #[must_use]
    pub fn with_retry_after(mut self, seconds: impl Into<String>) -> Self {
        self.retry_after = Some(seconds.into());
        self
    }
}

impl fmt::Display for BackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for BackendError {}

/// Why a call produced no response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallError {
    /// The server answered with an error.
    Backend(BackendError),
    /// The client time limit passed first. The server may still be working.
    TimedOut {
        /// The RPC.
        call: &'static str,
        /// The limit that passed.
        limit: Duration,
    },
    /// The MCP request was cancelled, so the RPC was dropped.
    Cancelled,
}

impl fmt::Display for CallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Backend(e) => e.fmt(f),
            Self::TimedOut { call, limit } => write!(
                f,
                "client timeout: {call} had no answer after {} s; the server may still be working",
                limit.as_secs()
            ),
            Self::Cancelled => {
                f.write_str("cancelled: the request was cancelled and the call dropped")
            }
        }
    }
}

impl std::error::Error for CallError {}

/// Why a Resource read or a Tool call has no result to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The call failed.
    Call(CallError),
    /// The server answered, but the answer cannot be used.
    Bad(String),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Call(e) => e.fmt(f),
            Self::Bad(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Failure {}

impl From<CallError> for Failure {
    fn from(e: CallError) -> Self {
        Self::Call(e)
    }
}
