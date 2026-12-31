//! Run a Python worker process and exchange JSON messages with it over stdin and stdout.
//!
//! [`PythonWorker`] starts a script that uses the `pawells_daemon` Python helper and calls its
//! methods. It needs a Tokio runtime with the IO and time drivers enabled.

mod client;
mod error;
mod framing;
mod process;
mod protocol;
mod python;

pub use client::{
    ExitHandler, ExitInfo, PythonWorker, RequestOptions, StderrHandler, WorkerOptions, WorkerState,
};
pub use error::{DaemonError, RemoteError};

/// Compiles the examples of the README.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;

// Kept under `tests/`, which the published crate leaves out, because it reads the shared vectors.
#[cfg(test)]
#[path = "../tests/unit/vectors.rs"]
mod vector_tests;
