use std::fmt;

use serde_json::Value;

/// The error object a worker sent. `message` and `data` are untrusted and can quote request data,
/// so `Debug` leaves them out.
#[derive(Clone, PartialEq)]
pub struct RemoteError {
    /// Matches `^[a-z][a-z0-9_]{0,63}$`.
    pub code: String,
    /// Text chosen by the worker.
    pub message: String,
    /// `None` if the worker sent no `data`.
    pub data: Option<Value>,
}

impl fmt::Debug for RemoteError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteError")
            .field("code", &self.code)
            .finish_non_exhaustive()
    }
}

/// The error of this crate. Its messages never contain worker output, environment values or
/// request data.
#[derive(Debug, Clone, thiserror::Error)]
#[non_exhaustive]
pub enum DaemonError {
    /// An option is invalid; the value names it.
    #[error("Invalid option: {0}.")]
    InvalidOptions(&'static str),
    /// No interpreter was found on `PATH`.
    #[error("No Python interpreter was found on PATH.")]
    PythonNotFound,
    /// The interpreter is older than the minimum version.
    #[error("Python {minimum} or later is required.")]
    PythonVersion {
        /// The configured minimum.
        minimum: String,
    },
    /// The process could not be started.
    #[error("{0}")]
    SpawnFailed(&'static str),
    /// The worker was not ready in time.
    #[error("The worker was not ready in time.")]
    StartTimeout,
    /// A distribution the worker requires is not installed.
    #[error("The worker is missing a dependency.")]
    DependencyMissing(Box<RemoteError>),
    /// The worker broke the protocol and was killed.
    #[error("{detail}")]
    Protocol {
        /// What was wrong, without any worker output.
        detail: String,
        /// The error of a `fatal` frame.
        remote: Option<Box<RemoteError>>,
    },
    /// The method name or the params cannot be encoded.
    #[error("The method name or the params cannot be encoded.")]
    Encode,
    /// The request is larger than the frame limit.
    #[error("The request is larger than the frame limit.")]
    FrameTooLarge,
    /// The result does not deserialize into the requested type.
    #[error("The result does not have the expected shape.")]
    Decode,
    /// No reply arrived in time.
    #[error("The request timed out.")]
    RequestTimeout,
    /// The queue of waiting requests is full.
    #[error("Too many requests are waiting.")]
    QueueFull,
    /// The worker ended before replying.
    #[error("{0}")]
    WorkerExited(&'static str),
    /// The worker has been shut down.
    #[error("The worker has been stopped.")]
    Stopped,
    /// The worker returned an error.
    #[error("The worker returned an error ({}).", .0.code)]
    Remote(Box<RemoteError>),
}

impl DaemonError {
    /// A stable name of the kind of error, shared with the Node.js host where both have it.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidOptions(_) => "invalid_options",
            Self::PythonNotFound => "python_not_found",
            Self::PythonVersion { .. } => "python_version",
            Self::SpawnFailed(_) => "spawn_failed",
            Self::StartTimeout => "start_timeout",
            Self::DependencyMissing(_) => "dependency_missing",
            Self::Protocol { .. } => "protocol",
            Self::Encode => "encode",
            Self::FrameTooLarge => "frame_too_large",
            Self::Decode => "decode",
            Self::RequestTimeout => "request_timeout",
            Self::QueueFull => "queue_full",
            Self::WorkerExited(_) => "worker_exited",
            Self::Stopped => "stopped",
            Self::Remote(_) => "remote",
        }
    }

    /// What the worker sent, for `remote`, `dependency_missing` and a `fatal` frame.
    pub fn remote(&self) -> Option<&RemoteError> {
        match self {
            Self::Remote(error) | Self::DependencyMissing(error) => Some(error),
            Self::Protocol { remote, .. } => remote.as_deref(),
            _ => None,
        }
    }
}
