# daemon

Inter-process communication between a Node.js or Rust host and a Python worker.

[![CI](https://github.com/PhillipAWells/daemon/actions/workflows/ci.yml/badge.svg?branch=dev)](https://github.com/PhillipAWells/daemon/actions/workflows/ci.yml)
[![Python](https://github.com/PhillipAWells/daemon/actions/workflows/python.yml/badge.svg?branch=dev)](https://github.com/PhillipAWells/daemon/actions/workflows/python.yml)
[![Release](https://github.com/PhillipAWells/daemon/actions/workflows/release.yml/badge.svg?event=push)](https://github.com/PhillipAWells/daemon/actions/workflows/release.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](./LICENSE)
[![Sponsor](https://img.shields.io/github/sponsors/PhillipAWells)](https://github.com/sponsors/PhillipAWells)

A Node.js or Rust host starts a Python worker and exchanges JSON messages with it, one per line, over stdin and stdout.

| Part | Description |
| --- | --- |
| [`@pawells/daemon`](packages/daemon/README.md) | Node.js host. Dev builds of 0.1.0 only, so far. |
| [`pawells-daemon`](crates/daemon/README.md) | Rust host. Dev builds of 0.1.0 only, so far. |
| [`pawells_daemon`](python/README.md) | Python helper for the worker |
| [Protocol](SPEC.md) | Wire format, version 1, with shared vectors in `testdata/vectors/` |

## Installation

Install the dev build. Without `@dev` you get an empty placeholder until the first release.

```bash
yarn add @pawells/daemon@dev
```

The npm package includes the Python helper.

For Rust, with the `pawells` registry set up as in the [crate README](crates/daemon/README.md#installation):

```toml
[dependencies]
pawells-daemon = { version = "0.1", registry = "pawells" }
```

Workers of a Rust host, and anyone else who needs the helper alone, install it as [its README](python/README.md) describes.

To work on the repository, with Node.js 22 or later, the latest stable Rust and Python 3.11 or later:

```bash
yarn install
sh scripts/check.sh
```

## Usage

```python
# worker.py
from pawells_daemon import Worker

worker = Worker()


@worker.method("add")
def add(params):
    return params["a"] + params["b"]


worker.run()
```

```ts
import { PythonWorker } from '@pawells/daemon';

const worker = new PythonWorker({ script: '/absolute/path/to/worker.py' });
await worker.request('add', { a: 1, b: 2 }); // 3
await worker.stop();
```

See the [package README](packages/daemon/README.md) or the [crate README](crates/daemon/README.md) for options and errors.

## License

[MIT](LICENSE)
