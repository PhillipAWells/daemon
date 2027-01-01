# @pawells/daemon

Run a Python worker from Node.js and exchange structured messages with it over stdin and stdout.

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](./LICENSE)
[![Sponsor](https://img.shields.io/github/sponsors/PhillipAWells)](https://github.com/sponsors/PhillipAWells)

There is no stable release of 0.1.0 yet, only dev builds.

## Installation

Install the dev build. Without `@dev` you get an empty placeholder until the first release.

```bash
yarn add @pawells/daemon@dev
```

The package is ESM-only, has no runtime dependencies and needs Node.js 22 or later and Python 3.11 or later. It includes the Python helper, `pawells_daemon`, so the worker needs no separate installation.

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

```ts
import { PythonWorker } from '@pawells/daemon';
import { fileURLToPath } from 'node:url';

const worker = new PythonWorker({ script: fileURLToPath(new URL('./worker.py', import.meta.url)) });

const sum = await worker.request<number>('add', { a: 1, b: 2 }); // 3
await worker.stop();
```

The worker starts on the first request and again on the next request after it ends. Call `stop()` when done: a running worker keeps the Node.js process alive.

## Options

| Option | Default | Description |
| --- | --- | --- |
| `script` | required | Absolute path of the worker script |
| `args` | `[]` | Arguments of the script |
| `python` | search of `PATH` | Absolute path of the interpreter |
| `cwd` | inherited | Working directory |
| `env` | `{}` | Variables added to the worker's environment |
| `inheritEnv` | `false` | Copy the whole environment instead of the allow-list |
| `bundledHelper` | `true` | Put the shipped `pawells_daemon` first on `PYTHONPATH` |
| `minPythonVersion` | `'3.11'` | Oldest accepted Python |
| `startTimeoutMs` | `30000` | Time to become ready |
| `requestTimeoutMs` | `60000` | Time to answer a request |
| `shutdownTimeoutMs` | `5000` | Time to exit before the process tree is killed |
| `maxConcurrent` | `1` | Requests in flight at once; also raise `max_workers` in the worker |
| `maxQueued` | `1000` | Requests waiting for a slot |
| `maxFrameBytes` | `8388608` | Largest message in bytes |
| `killOnTimeout` | `false` | Kill the worker when a request times out |
| `onStderr` | none | `(line: string) => void` |
| `onExit` | none | `({ code, signal, expected }) => void` |

`request(method, params?, { timeoutMs?, signal? })` calls a method. `start()` starts the worker early, `stop()` ends it for good, `state` is `idle`, `starting`, `ready`, `stopping` or `stopped`, and `stderrTail` holds the last 50 lines of stderr.

## Errors

Every failure is a `DaemonError` with a `code`. Its `message` never contains worker output, environment values or request data.

| `code` | Meaning |
| --- | --- |
| `invalid_options` | An option is invalid |
| `python_not_found` | No interpreter on `PATH` |
| `python_version` | The interpreter is older than `minPythonVersion` |
| `spawn_failed` | The process could not be started |
| `start_timeout` | The worker was not ready in time |
| `dependency_missing` | A distribution named in `requires` is not installed |
| `protocol` | The worker broke the protocol and was killed |
| `encode` | The method name or `params` cannot be encoded |
| `frame_too_large` | The request exceeds `maxFrameBytes` |
| `request_timeout` | No reply in time |
| `aborted` | The `signal` fired |
| `queue_full` | `maxQueued` requests are waiting |
| `worker_exited` | The worker ended before replying |
| `stopped` | `stop()` was called |
| `remote` | The worker returned an error; see `error.remote` |

`error.remote` holds the worker's `code`, `message` and `data`. They can quote request data, so do not log them blindly. The same applies to `stderrTail`.

## Limitations

- A hung handler with `killOnTimeout` off blocks later requests until they time out.
- A worker that crashes at once restarts once per request; there is no backoff.
- Descendants that start their own process group, or outlive a worker that exited cleanly, are not killed.
- Output written to stdout before `Worker()` is created is a `protocol` error.
- On Windows, native code that holds the original stdout handle could bypass the redirection. The host then fails with `protocol`.
- The lookup takes the first `python.exe` or `python3.exe` on `PATH`. If that is a placeholder, pass `python`.
- Integers beyond 2^53 - 1 are rejected. Send them as strings.

## Migrating from `@pawells/nodejs-python-ipc`

This package replaces it and is not compatible: the wire format changed, so workers must use `pawells_daemon`.

| Old | New |
| --- | --- |
| Subclass of `PythonIpcManager` | `new PythonWorker({ script, minPythonVersion })` |
| `getRequiredPackages()` | `Worker(requires=[...])` in the worker |
| `initialize()` | `start()` |
| `send(type, data)` | `request(method, params)` |
| `destroy()` | `stop()`, which is final |
| `isInitialized` | `state === 'ready'` |
| `ProcessEvents` | `onExit` |
| `setupSignalHandlers()` | Handle signals in the application and call `stop()` |
| `logger`, `DEBUG` | `onStderr` |
| `PYTHON_PATH` | The `python` option |
| Inherited environment | Allow-list; `env` or `inheritEnv` for more |

## License

[MIT](./LICENSE)
