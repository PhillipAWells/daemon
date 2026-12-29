# @pawells/daemon

Behaviour of the Node.js host. The wire format is in [the protocol specification](https://github.com/PhillipAWells/daemon/blob/main/SPEC.md); options and error codes are listed in `README.md`.

## Exports

`PythonWorker`, `DaemonError`, and the types `PythonWorkerOptions`, `RequestOptions`, `WorkerState`, `ExitInfo`, `DaemonErrorCode` and `RemoteError`.

## Lifecycle

- `start()` is idempotent. It resolves when the worker has sent `ready`.
- `request()` starts the worker if needed. Its params are encoded at the call, before it waits.
- After the worker ends, or is given up, the state is `idle` and the next request starts a new one. Sent requests fail; queued requests go to the new worker.
- `stop()` is final and idempotent. Queued requests and a start in progress fail with `stopped`. It closes stdin, delivers replies that still arrive, waits `shutdownTimeoutMs`, then kills the process tree. Unanswered requests fail with `stopped`.
- `onExit` is called once for each process that was spawned. `expected` is true only after `stop()`.
- Errors thrown by `onStderr` and `onExit` are ignored.

## Requests

- At most `maxConcurrent` are in flight. Others wait in order; more than `maxQueued` waiting fails with `queue_full`.
- The timeout starts when the frame is queued for writing. The start of the worker is bounded by `startTimeoutMs` instead.
- A timeout or an abort is local: the worker is not told, and its late reply is ignored.
- With `killOnTimeout`, the timed-out request fails with `request_timeout` and the other sent requests with `worker_exited`.
- A `fatal` frame gives `dependency_missing` for that code and `protocol` otherwise.
- A line that cannot be decoded, for whatever reason, fails the session with `protocol`. It never throws in the host.

## Process

- Interpreter: the `python` option, else a search of the absolute `PATH` entries: `python3` then `python` on Unix, `python.exe` then `python3.exe` on Windows. The current directory and batch files are never used.
- Environment: the allow-list, then `env`, or the whole parent environment and then `env` with `inheritEnv`. The allow-list is `PATH HOME USER LOGNAME LANG TZ TMPDIR SHELL LC_*` on Unix and `SystemRoot ComSpec PATH PATHEXT TEMP TMP USERPROFILE APPDATA LOCALAPPDATA windir ProgramData` on Windows. The host always sets `PYTHONUTF8=1` and `PAWELLS_DAEMON_MAX_FRAME_BYTES`, and with `bundledHelper` puts the shipped helper first on `PYTHONPATH`.
- No shell. The script and `python` must be absolute.
- On Unix the worker leads its own process group, which is killed as a whole. On Windows its window is hidden and the tree is killed with `%SystemRoot%\System32\taskkill.exe /t /f`. A process that has been reaped is never signalled.
- stderr is always read. Lines are cut at 8 KiB and the last 50 are kept.
- One second after the worker exits, its pipes are closed even if a descendant still holds them.

## Trust model

Host options (script, interpreter, environment) are trusted configuration. `params` and `result` are untrusted data. The worker is not sandboxed and runs with the rights of the host user.
