# pawells_daemon

Public surface of the Python helper. The wire format is in [the protocol specification](../SPEC.md). Everything else in the package is private.

## `Worker(max_workers=1, requires=())`

- Takes over stdio: the protocol moves to duplicates of descriptors 0 and 1, descriptor 0 then reads the null device and descriptor 1 writes to stderr. Only one instance can be created in a process.
- `max_workers` is the number of handler threads.
- `requires` lists distribution names, without version specifiers, checked with `importlib.metadata`.
- The frame limit comes from `PAWELLS_DAEMON_MAX_FRAME_BYTES`, default 8 MiB.

## `Worker.method(name)`

Decorator that registers a handler, called with the request's `params` (`None` if absent). The name must be a valid protocol method and not registered yet, else `ValueError`. Only registered handlers can be called.

## `Worker.run()`

- A missing requirement sends `fatal` `dependency_missing` and exits with status 1.
- Sends `ready`, then serves requests until stdin ends. Running and queued handlers get 2 s to finish, then the process exits with status 0.
- A bad or unexpected frame sends `fatal` with its decode error code and exits with status 1.
- It does not return.

Handler outcomes:

| Handler | Reply |
| --- | --- |
| Returns a value | `result` |
| Returns a value that cannot be encoded | `error` `encode_error` |
| Returns a value beyond the frame limit | `error` `frame_too_large` |
| Raises `RequestError` | `error` with its `code`, `message` and `data` |
| Raises anything else | `error` `internal` with `TypeName: message` cut to 1000 characters; the traceback goes to stderr only |
| Unknown method | `error` `unknown_method` |

Handlers are synchronous.

## `RequestError(code, message, data=None)`

`code` must match `^[a-z][a-z0-9_]{0,63}$`, else `ValueError`.

## `__version__`

The version of the helper, also sent in `ready`.

## Trust model

The script and its environment are trusted configuration of the host. `params` is untrusted data: validate it. The worker is not sandboxed and runs with the rights of the host user. The helper uses no `pickle` and no `eval`.
