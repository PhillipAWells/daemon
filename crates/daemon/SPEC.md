# pawells-daemon

Behaviour of the Rust host. The wire format is in [the protocol specification](https://github.com/PhillipAWells/daemon/blob/main/SPEC.md); options and error codes are listed in `README.md`.

## Exports

`PythonWorker`, `WorkerOptions`, `RequestOptions`, `WorkerState`, `ExitInfo`, `StderrHandler`, `ExitHandler`, `DaemonError` and `RemoteError`. `DaemonError` and the option structs are non-exhaustive.

## Lifecycle

- `PythonWorker::new` checks the options and starts nothing.
- `start()` is idempotent. It completes when the worker has sent `ready`.
- `request()` starts the worker if needed. Its params are encoded when the future is first polled, before it waits.
- After the worker ends, or is given up, the state is `Idle` and the next request starts a new one. Sent requests fail; queued requests go to the new worker.
- `shutdown()` is final and idempotent. Queued requests and a start in progress fail with `stopped`. It closes stdin, delivers replies that still arrive, waits `shutdown_timeout`, then kills the process tree. Unanswered requests fail with `stopped`. Dropping its future does not cancel the shutdown.
- Dropping the `PythonWorker` begins the same shutdown. If the Tokio runtime ends first, only the worker process itself is killed.
- `on_exit` is called once for each process that was spawned, before its unanswered requests fail. `expected` is true only after a shutdown.
- A panic in `on_stderr` or `on_exit` is caught.

## Requests

- At most `max_concurrent` are in flight. Others wait in order; more than `max_queued` waiting fails with `queue_full`.
- The timeout starts when the frame is queued for writing. The start of the worker is bounded by `start_timeout` instead.
- A timeout, or dropping the future, is local: the worker is not told, and its late reply is ignored. A dropped request frees its slot, and its frame is still written whole.
- With `kill_on_timeout`, the timed-out request fails with `request_timeout` and the other sent requests with `worker_exited`.
- A `fatal` frame gives `dependency_missing` for that code and `protocol` otherwise.
- A line that cannot be decoded, for whatever reason, fails the session with `protocol`.
- A result that does not deserialize into the requested type fails that request with `decode`. The Node.js host has no such code, because it does not check the shape of a result.
- A non-finite float in params is sent as `null`, as `serde_json` writes it.

## Process

- Interpreter: the `python` option, else a search of the absolute `PATH` entries: `python3` then `python` on Unix, `python.exe` then `python3.exe` on Windows. The current directory and batch files are never used.
- Environment: the allow-list, then `env`, or the whole parent environment and then `env` with `inherit_env`. The allow-list is `PATH HOME USER LOGNAME LANG TZ TMPDIR SHELL LC_*` on Unix and `SystemRoot ComSpec PATH PATHEXT TEMP TMP USERPROFILE APPDATA LOCALAPPDATA windir ProgramData` on Windows. The host always sets `PYTHONUTF8=1` and `PAWELLS_DAEMON_MAX_FRAME_BYTES`.
- The crate does not ship the Python helper; the worker must be able to import it.
- No shell. The script and `python` must be absolute.
- On Unix the worker leads its own process group, which is killed as a whole with `/bin/kill`, or `/usr/bin/kill`; without either, only the worker is killed. On Windows its window is hidden and the tree is killed with `%SystemRoot%\System32\taskkill.exe /t /f`. A process that has been reaped is never signalled.
- stderr is always read. Lines are cut at 8 KiB and the last 50 are kept.
- One second after the worker exits, its pipes are closed even if a descendant still holds them.

## Trust model

Host options (script, interpreter, environment) are trusted configuration. `params` and `result` are untrusted data. The worker is not sandboxed and runs with the rights of the host user.
