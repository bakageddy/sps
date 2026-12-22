use std::time::Duration;

use reqwest::StatusCode;
use serde::Deserialize;

use super::cancel::Cancelled;

pub type Result<T> = std::result::Result<T, Error>;

/// The JSON body Glowroot sends with an HTTP 500: the exception class and
/// text, then the Java stack trace.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GlowrootError {
    pub message: String,
    #[serde(default)]
    pub stack_trace: String,
}

impl GlowrootError {
    /// Central answers these when its Cassandra driver is overloaded or a
    /// read could not reach enough replicas; both go away if we back off.
    const TRANSIENT: [&'static str; 2] = [
        "com.datastax.oss.driver.api.core.RequestThrottlingException",
        "com.datastax.oss.driver.api.core.servererrors.ReadFailureException",
    ];

    pub fn should_retry(&self) -> bool {
        let message = self.message.trim_start();
        Self::TRANSIENT
            .iter()
            .any(|prefix| message.starts_with(prefix))
    }
}

impl std::fmt::Display for GlowrootError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(first_line(&self.message))
    }
}

impl std::error::Error for GlowrootError {}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Invalid collector URL: {0}")]
    Url(#[from] url::ParseError),

    #[error("Unsupported URL scheme `{0}`, use http or https")]
    Scheme(String),

    #[error("Request to the collector failed: {0}")]
    Http(#[from] reqwest::Error),

    #[error("Collector answered {status}: {}", first_line(.body))]
    Status {
        status: StatusCode,
        body: String,
        /// how long the collector asked us to wait (`Retry-After`, in seconds)
        retry_after: Option<Duration>,
    },

    #[error("Glowroot reported: {0}")]
    Glowroot(#[from] GlowrootError),

    #[error("Incorrect username or password")]
    IncorrectLogin,

    #[error("Unexpected answer from the collector: {0}")]
    Unexpected(&'static str),

    #[error("Request cannot be cloned, avoid streaming bodies")]
    RequestClone,

    #[error("Database error: {0}")]
    Store(#[from] crate::store::error::Error),

    #[error("Background task failed: {0}")]
    Task(String),

    #[error("Gave up after {attempts} attempts: {last}")]
    RetriesExhausted { attempts: u32, last: Box<Error> },

    #[error(transparent)]
    Cancelled(#[from] Cancelled),
}

impl Error {
    /// A non-success answer: a 500 carrying Glowroot's JSON body becomes
    /// [`Error::Glowroot`], everything else keeps its status and raw body.
    pub fn from_response(status: StatusCode, body: String) -> Self {
        if status == StatusCode::INTERNAL_SERVER_ERROR
            && let Ok(error) = serde_json::from_str::<GlowrootError>(&body)
        {
            return Self::Glowroot(error);
        }
        Self::Status {
            status,
            body,
            retry_after: None,
        }
    }

    /// Record the collector's `Retry-After` (seconds form only).
    pub fn with_retry_after(mut self, header: Option<&str>) -> Self {
        if let Self::Status { retry_after, .. } = &mut self {
            *retry_after = header
                .and_then(|value| value.trim().parse::<u64>().ok())
                .map(Duration::from_secs);
        }
        self
    }

    /// The error behind any retries.
    pub fn root(&self) -> &Error {
        match self {
            Self::RetriesExhausted { last, .. } => last.root(),
            other => other,
        }
    }

    /// The collector is telling us to slow down: HTTP 503 or 429, or Central's
    /// Cassandra throttling. Every request of the run should back off together.
    pub fn is_overload(&self) -> bool {
        match self.root() {
            Self::Glowroot(error) => error.should_retry(),
            Self::Status { status, .. } => matches!(status.as_u16(), 429 | 503),
            _ => false,
        }
    }

    pub fn retry_after(&self) -> Option<Duration> {
        match self.root() {
            Self::Status { retry_after, .. } => *retry_after,
            _ => None,
        }
    }

    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled(_))
    }

    /// Glowroot answers 404 for a trace part the trace never had.
    pub fn is_not_found(&self) -> bool {
        matches!(self, Self::Status { status, .. } if *status == StatusCode::NOT_FOUND)
    }

    /// The session expired or lost its permissions: every further request of a
    /// run would fail the same way.
    pub fn is_unauthorized(&self) -> bool {
        matches!(self, Self::Status { status, .. }
            if *status == StatusCode::UNAUTHORIZED || *status == StatusCode::FORBIDDEN)
    }

    /// Worth another attempt after a pause: overload, a gateway hiccup, or the
    /// connection itself failing. Everything else would fail the same way.
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Glowroot(error) => error.should_retry(),
            Self::Status { status, .. } => matches!(status.as_u16(), 429 | 502 | 503 | 504),
            Self::Http(error) => error.is_timeout() || error.is_connect(),
            _ => false,
        }
    }
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or("").trim()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glowroot(message: &str) -> Error {
        Error::from_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!(r#"{{"message":"{message}","stackTrace":"at x"}}"#),
        )
    }

    #[test]
    fn a_throttled_500_is_retryable() {
        let error = glowroot(
            "com.datastax.oss.driver.api.core.RequestThrottlingException: Rate limit reached",
        );
        assert!(matches!(error, Error::Glowroot(_)));
        assert!(error.is_retryable());
    }

    #[test]
    fn any_other_application_error_is_not() {
        assert!(
            !glowroot("java.lang.NullPointerException: Unexpected attribute: limit").is_retryable()
        );
    }

    #[test]
    fn a_500_without_the_json_body_keeps_its_status() {
        let error = Error::from_response(StatusCode::INTERNAL_SERVER_ERROR, "boom".into());
        assert!(matches!(error, Error::Status { .. }));
        assert!(!error.is_retryable());
    }

    #[test]
    fn gateway_statuses_retry_but_client_errors_do_not() {
        let status =
            |code| Error::from_response(StatusCode::from_u16(code).unwrap(), String::new());
        assert!(status(503).is_retryable());
        assert!(status(429).is_retryable());
        assert!(!status(404).is_retryable());
        assert!(!status(403).is_retryable());
        assert!(status(404).is_not_found());
    }

    #[test]
    fn overload_is_503_429_or_throttling_even_behind_retries() {
        let status =
            |code| Error::from_response(StatusCode::from_u16(code).unwrap(), String::new());
        assert!(status(503).is_overload());
        assert!(status(429).is_overload());
        assert!(!status(502).is_overload());
        assert!(
            glowroot("com.datastax.oss.driver.api.core.RequestThrottlingException: busy")
                .is_overload()
        );
        let exhausted = Error::RetriesExhausted {
            attempts: 5,
            last: Box::new(status(503).with_retry_after(Some("7"))),
        };
        assert!(exhausted.is_overload());
        assert_eq!(exhausted.retry_after(), Some(Duration::from_secs(7)));
        assert_eq!(
            status(503).with_retry_after(Some("soon")).retry_after(),
            None
        );
    }

    #[test]
    fn the_message_shows_only_the_first_line() {
        let error = Error::from_response(StatusCode::BAD_REQUEST, "first\nsecond".into());
        assert_eq!(
            error.to_string(),
            "Collector answered 400 Bad Request: first"
        );
    }
}
