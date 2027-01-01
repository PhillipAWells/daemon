# pawells-daemon

The Python side of [daemon](https://github.com/PhillipAWells/daemon): serve requests from a host process over stdin and stdout.

## Installation

The npm package `@pawells/daemon` includes this helper and puts it on `PYTHONPATH`, so its workers need nothing else. Otherwise install it from Git, at the release tag you use, such as `v0.1.0-dev.1`:

```bash
pip install "git+https://github.com/PhillipAWells/daemon@<tag>#subdirectory=python"
```

It is not published to PyPI. Do not install it by name alone.

It needs Python 3.11 or later and only the standard library.

## Usage

```python
from pawells_daemon import RequestError, Worker

worker = Worker(max_workers=1, requires=["numpy"])


@worker.method("add")
def add(params):
    if not isinstance(params, dict):
        raise RequestError("bad_params", "Expected an object.")
    return params["a"] + params["b"]


worker.run()
```

Create the `Worker` before importing libraries that print: it takes over stdout, after which `print()` goes to stderr.

## License

MIT
