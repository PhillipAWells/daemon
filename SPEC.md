# Protocol version 1

This file specifies the wire format between a host and a worker. Host and helper APIs are specified in `packages/daemon/SPEC.md`, `crates/daemon/SPEC.md` and `python/SPEC.md`.

## Transport

- The host writes to the worker's stdin. The worker writes to its stdout.
- stderr is free-form log text and carries no protocol data.
- Shutdown is end of file on stdin. There is no shutdown message.

## Framing

- One frame is one UTF-8 JSON object on one line, ended by LF (byte `0x0A`).
- A receiver splits on byte `0x0A` only. U+2028 and U+2029 may appear raw inside strings.
- One trailing CR is stripped. Empty lines are ignored.
- The limit for one frame is 8 MiB (8388608 bytes) by default. It counts the bytes before the LF, including a trailing CR.
- The host passes its limit to the worker in the environment variable `PAWELLS_DAEMON_MAX_FRAME_BYTES`.
- A receiver never buffers more than the limit: a longer line fails as soon as the limit is passed, with or without its LF.
- Data after the last LF at end of stream is discarded.

## Messages

Every frame has `"v": 1` and a string `"type"`.

| `type` | Direction | Fields |
| --- | --- | --- |
| `ready` | worker to host, first frame, once | `python` (string, such as `"3.13.1"`), `helper` (string) |
| `request` | host to worker | `id`, `method`, `params` (any JSON, optional) |
| `response` | worker to host | `id`, and exactly one of `result` or `error` |
| `fatal` | worker to host, then exit | `error` |

- `id` is a string of 1 to 128 characters (Unicode code points).
- `method` matches `^[A-Za-z_][A-Za-z0-9_.-]{0,127}$`.
- `error` is `{ "code": string, "message": string, "data"?: any }`, where `code` matches `^[a-z][a-z0-9_]{0,63}$`.
- A field that is present with the value `null` counts as present.

The helper sets these `error.code` values: `unknown_method`, `internal`, `encode_error`, `frame_too_large`, `dependency_missing`, and in a `fatal` frame any decode error code below.

```json
{"v":1,"type":"ready","python":"3.13.1","helper":"0.1.0"}
{"v":1,"type":"request","id":"1","method":"add","params":{"a":1,"b":2}}
{"v":1,"type":"response","id":"1","result":3}
{"v":1,"type":"response","id":"2","error":{"code":"unknown_method","message":"Unknown method."}}
```

## Encoding

An encoder rejects a payload (`params`, `result` or `error.data`) that:

- contains `NaN` or `Infinity`;
- contains a string or key with a lone surrogate;
- is nested deeper than 64 arrays and objects (a scalar has depth 0, `[1]` has depth 1);
- would be written as an integer literal outside plus or minus 2^53 - 1, which JavaScript cannot read exactly. Send such values as strings.

A Rust encoder built on `serde_json` writes a non-finite float as `null`; document this in its API.

## Decoding

A decoder checks a frame in this order and reports the first failure.

| Code | Cause |
| --- | --- |
| `frame_too_large` | The line is longer than the limit (reported by the splitter) |
| `invalid_utf8` | The bytes are not valid UTF-8 |
| `invalid_json` | Not JSON; a byte order mark; a `NaN` or `Infinity` token; a number too large for a 64-bit float; a lone surrogate in any string or key; more than 127 nested arrays and objects |
| `invalid_message` | Not an object; no `v`; no string `type`; a missing or invalid field |
| `unsupported_version` | `v` is present and is not the number 1 |
| `unknown_type` | `type` is a string that is not listed above |

- Unknown fields are ignored. An unknown `type` or `v` is an error, so a new message type needs a new protocol version.

## Failure rules

- A decode error, or a frame sent in the wrong direction, is fatal for the connection. A host kills the worker and its process tree and fails all sent requests. A worker sends `fatal` and exits.
- Lines that are not protocol frames are never skipped silently.
- A `response` whose `id` is not pending is ignored (a late reply after a timeout).
- An oversize outgoing request fails that request only.
- An oversize result, or a result that cannot be encoded, becomes an `error` response with `frame_too_large` or `encode_error`.

## Shared vectors

Every implementation runs the files in `testdata/vectors/` and agrees on every case.

- `protocol.json`
  - `decode`: `{ name, line | lineBase64, message }` or `{ name, line | lineBase64, error }`. `message` holds only the known fields.
  - `encode`: `{ name, message, error? }`. Without `error`, the encoded frame decodes back to `message`. Compare parsed values, not bytes, because key order differs. `error` is `invalid_message` for a bad message field and `encode_error` for a rejected payload.
- `framing.json`: `{ name, maxFrameBytes, chunksBase64, frames, error? }`. `frames` lists the lines delivered, in order, before any `error`.

## Trust model

- Host options (script, interpreter, environment) are trusted configuration.
- `params` and `result` are untrusted data.
- The worker is not sandboxed and runs with the rights of the host user.
