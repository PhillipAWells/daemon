# pawells-daemon

Run a Python worker from Rust and exchange structured messages with it over stdin and stdout.

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://github.com/PhillipAWells/daemon/blob/main/LICENSE)
[![Sponsor](https://img.shields.io/github/sponsors/PhillipAWells)](https://github.com/sponsors/PhillipAWells)

Version 0.1.0 is not released yet.

## Installation

Once released, add the registry to `.cargo/config.toml`:

```toml
[registries.pawells]
index = "sparse+https://cargo-registry.pragma-once.net/"
```

and the dependency to `Cargo.toml`:

```toml
[dependencies]
pawells-daemon = { version = "0.1", registry = "pawells" }
tokio = { version = "1.47", features = ["macros", "rt"] }
```

The crate needs a Tokio runtime with the IO and time drivers, and Python 3.11 or later. The worker uses the Python helper, which the crate does not include. Install it from Git, at a release tag once there is one:

```bash
pip install "git+https://github.com/PhillipAWells/daemon@<tag>#subdirectory=python"
```

It is not published to PyPI. Do not install it by name alone.

## Usage

The worker, `worker.py`:

```python
from pawells_daemon import Worker

worker = Worker()  # Create it before importing libraries that print.


@worker.method("add")
def add(params):
    return params["a"] + params["b"]


worker.run()
```

The host:

```rust,no_run
use pawells_daemon::{DaemonError, PythonWorker, WorkerOptions};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), DaemonError> {
    let script = std::env::current_dir()
        .map_err(|_| DaemonError::InvalidOptions("script"))?
        .join("worker.py");
    let worker = PythonWorker::new(WorkerOptions::new(script))?;

    let params = std::collections::HashMap::from([("a", 1), ("b", 2)]);
    let sum: i64 = worker.request("add", &params).await?;
    println!("{sum}"); // 3

    worker.shutdown().await;
    Ok(())
}
```

The worker starts on the first request and again on the next request after it ends. Dropping the `PythonWorker` begins a shutdown; `shutdown().await` waits for it.

## Options

`WorkerOptions::new(script)` sets the defaults; change its fields.

| Field | Default | Description |
| --- | --- | --- |
| `script` | required | Absolute path of the worker script |
| `args` | empty | Arguments of the script |
| `python` | search of `PATH` | Absolute path of the interpreter |
| `cwd` | inherited | Working directory |
| `env` | empty | Variables added to the worker's environment |
| `inherit_env` | `false` | Copy the whole environment instead of the allow-list |
| `min_python_version` | `"3.11"` | Oldest accepted Python |
| `start_timeout` | 30 s | Time to become ready |
| `request_timeout` | 60 s | Time to answer a request |
| `shutdown_timeout` | 5 s | Time to exit before the process tree is killed |
| `max_concurrent` | 1 | Requests in flight at once; also raise `max_workers` in the worker |
| `max_queued` | 1000 | Requests waiting for a slot |
| `max_frame_bytes` | 8388608 | Largest message in bytes |
| `kill_on_timeout` | `false` | Kill the worker when a request times out |
| `on_stderr` | none | Called with each line of stderr |
| `on_exit` | none | Called with `ExitInfo { code, signal, expected }` |

`request(method, &params)` calls a method, and `request_with(method, &params, RequestOptions::with_timeout(..))` sets its timeout. Drop the future to stop waiting. `start()` starts the worker early, `shutdown()` ends it for good, `state()` returns a `WorkerState` and `stderr_tail()` the last 50 lines of stderr.

## Errors

Every failure is a `DaemonError`; `code()` returns a stable name. Its messages never contain worker output, environment values or request data.

| `code()` | Meaning |
| --- | --- |
| `invalid_options` | An option is invalid |
| `python_not_found` | No interpreter on `PATH` |
| `python_version` | The interpreter is older than `min_python_version` |
| `spawn_failed` | The process could not be started |
| `start_timeout` | The worker was not ready in time |
| `dependency_missing` | A distribution named in `requires` is not installed |
| `protocol` | The worker broke the protocol and was killed |
| `encode` | The method name or the params cannot be encoded |
| `frame_too_large` | The request exceeds `max_frame_bytes` |
| `decode` | The result does not deserialize into the requested type (this host only) |
| `request_timeout` | No reply in time |
| `queue_full` | `max_queued` requests are waiting |
| `worker_exited` | The worker ended before replying |
| `stopped` | `shutdown()` was called |
| `remote` | The worker returned an error; see `remote()` |

`remote()` holds the worker's `code`, `message` and `data`. The last two can quote request data, so do not log them blindly. The same applies to `stderr_tail()`.

## Limitations

- `serde_json` writes a non-finite float as `null`, so `NaN` and `Infinity` in `params` are not reported.
- Integers beyond 2^53 - 1 are rejected. Send them as strings.
- A hung handler with `kill_on_timeout` off blocks later requests until they time out.
- A worker that crashes at once restarts once per request; there is no backoff.
- Descendants that start their own process group, or outlive a worker that exited cleanly, are not killed.
- Output written to stdout before `Worker()` is created is a `protocol` error.
- On Windows, native code that holds the original stdout handle could bypass the redirection. The host then fails with `protocol`.
- On Windows, a descendant that holds the worker's output open after the worker ends can delay the shutdown of the Tokio runtime until it exits.
- The lookup takes the first `python.exe` or `python3.exe` on `PATH`. If that is a placeholder, set `python`.

## License

MIT
