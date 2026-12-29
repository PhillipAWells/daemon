"""Codec and line splitter for protocol version 1 (see SPEC.md in the repository root)."""

from __future__ import annotations

import json
import math
import re
from typing import Any

DEFAULT_MAX_FRAME_BYTES = 8 * 1024 * 1024
MAX_PAYLOAD_DEPTH = 64
MAX_TEXT_DEPTH = 127
_MAX_SAFE_INTEGER = 2**53 - 1

METHOD_PATTERN = re.compile(r"[A-Za-z_][A-Za-z0-9_.-]{0,127}")
CODE_PATTERN = re.compile(r"[a-z][a-z0-9_]{0,63}")
_SURROGATE = re.compile("[\ud800-\udfff]")
# Strings are matched whole, so that brackets inside them are not counted. The quantifiers are
# possessive: otherwise the matcher keeps backtracking state for every escape.
_STRING_OR_BRACKET = re.compile(r'"[^"\\]*+(?:\\.[^"\\]*+)*+"?|[\[\]{}]', re.DOTALL)


class ProtocolError(Exception):
    """A frame that breaks the protocol. ``code`` is one of the codes in SPEC.md."""

    def __init__(self, code: str, message: str) -> None:
        super().__init__(message)
        self.code = code
        self.message = message


def _invalid_json() -> ProtocolError:
    return ProtocolError("invalid_json", "The frame is not valid JSON.")


def _invalid_message() -> ProtocolError:
    return ProtocolError("invalid_message", "The frame is not a valid message.")


def _check_text_depth(text: str) -> None:
    depth = 0
    for match in _STRING_OR_BRACKET.finditer(text):
        token = match.group()
        if token in ("[", "{"):
            depth += 1
            if depth > MAX_TEXT_DEPTH:
                raise _invalid_json()
        elif token in ("]", "}"):
            depth -= 1


def _reject_constant(_: str) -> Any:
    raise _invalid_json()


def _parse_float(text: str) -> float:
    value = float(text)
    if math.isinf(value):
        raise _invalid_json()
    return value


def _parse_int(text: str) -> int:
    _parse_float(text)
    return int(text)


def _check_surrogates(value: Any) -> None:
    if isinstance(value, str):
        if _SURROGATE.search(value):
            raise _invalid_json()
    elif isinstance(value, list):
        for item in value:
            _check_surrogates(item)
    elif isinstance(value, dict):
        for key, item in value.items():
            _check_surrogates(key)
            _check_surrogates(item)


def _is_id(value: Any) -> bool:
    return isinstance(value, str) and 1 <= len(value) <= 128


def _read_error(value: Any) -> dict[str, Any]:
    if not isinstance(value, dict):
        raise _invalid_message()
    code, message = value.get("code"), value.get("message")
    if not isinstance(code, str) or not CODE_PATTERN.fullmatch(code) or not isinstance(message, str):
        raise _invalid_message()
    error = {"code": code, "message": message}
    if "data" in value:
        error["data"] = value["data"]
    return error


def read_message(value: Any) -> dict[str, Any]:
    """Validates a parsed frame and returns it with its known fields only."""
    if not isinstance(value, dict) or "v" not in value:
        raise _invalid_message()
    version = value["v"]
    if isinstance(version, bool) or not isinstance(version, (int, float)) or version != 1:
        raise ProtocolError("unsupported_version", "The protocol version is not supported.")
    kind = value.get("type")
    if not isinstance(kind, str):
        raise _invalid_message()
    if kind == "ready":
        python, helper = value.get("python"), value.get("helper")
        if not isinstance(python, str) or not isinstance(helper, str):
            raise _invalid_message()
        return {"v": 1, "type": kind, "python": python, "helper": helper}
    if kind == "request":
        ident, method = value.get("id"), value.get("method")
        if not _is_id(ident) or not isinstance(method, str) or not METHOD_PATTERN.fullmatch(method):
            raise _invalid_message()
        request = {"v": 1, "type": kind, "id": ident, "method": method}
        if "params" in value:
            request["params"] = value["params"]
        return request
    if kind == "response":
        ident = value.get("id")
        if not _is_id(ident) or ("result" in value) == ("error" in value):
            raise _invalid_message()
        if "result" in value:
            return {"v": 1, "type": kind, "id": ident, "result": value["result"]}
        return {"v": 1, "type": kind, "id": ident, "error": _read_error(value["error"])}
    if kind == "fatal":
        return {"v": 1, "type": kind, "error": _read_error(value.get("error"))}
    raise ProtocolError("unknown_type", "The message type is unknown.")


def decode_frame(line: bytes) -> dict[str, Any]:
    """Decodes one line, without its line ending."""
    try:
        text = line.decode("utf-8")
    except UnicodeDecodeError:
        raise ProtocolError("invalid_utf8", "The frame is not valid UTF-8.") from None
    _check_text_depth(text)
    try:
        value = json.loads(text, parse_constant=_reject_constant, parse_float=_parse_float, parse_int=_parse_int)
    except (ValueError, RecursionError):
        raise _invalid_json() from None
    _check_surrogates(value)
    return read_message(value)


def _check_payload(value: Any, depth: int) -> None:
    if isinstance(value, str):
        if _SURROGATE.search(value):
            raise ValueError("lone surrogate")
    elif isinstance(value, bool) or value is None:
        return
    elif isinstance(value, int):
        if abs(value) > _MAX_SAFE_INTEGER:
            raise ValueError("unsafe integer")
    elif isinstance(value, float):
        if not math.isfinite(value):
            raise ValueError("non-finite number")
    elif isinstance(value, (list, tuple, dict)):
        if depth >= MAX_PAYLOAD_DEPTH:
            raise ValueError("too deep")
        if isinstance(value, dict):
            for key, item in value.items():
                if not isinstance(key, str):
                    raise ValueError("key is not a string")
                _check_payload(key, depth + 1)
                _check_payload(item, depth + 1)
        else:
            for item in value:
                _check_payload(item, depth + 1)
    else:
        raise ValueError("unsupported type")


def encode_frame(message: dict[str, Any], max_frame_bytes: int = DEFAULT_MAX_FRAME_BYTES) -> bytes:
    """Encodes a message as one line, without the LF."""
    checked = read_message(message)
    try:
        if "params" in checked:
            _check_payload(checked["params"], 0)
        if "result" in checked:
            _check_payload(checked["result"], 0)
        if "error" in checked:
            error = checked["error"]
            _check_payload(error["message"], 0)
            if "data" in error:
                _check_payload(error["data"], 0)
        for name in ("id", "python", "helper"):
            if name in checked:
                _check_payload(checked[name], 0)
        frame = json.dumps(checked, ensure_ascii=False, allow_nan=False, separators=(",", ":")).encode("utf-8")
    except Exception:
        # A handler's result can be any object, and can fail in any way.
        raise ProtocolError("encode_error", "The value cannot be encoded as JSON.") from None
    if len(frame) > max_frame_bytes:
        raise ProtocolError("frame_too_large", "The frame is too large.")
    return frame


class LineSplitter:
    """Splits a byte stream on LF, never holding more than ``max_frame_bytes`` of a line."""

    def __init__(self, max_frame_bytes: int = DEFAULT_MAX_FRAME_BYTES) -> None:
        self._max = max_frame_bytes
        self._pending = bytearray()

    def push(self, chunk: bytes):
        """Yields the non-empty lines completed by ``chunk``. Raises ``ProtocolError``."""
        start = 0
        while True:
            end = chunk.find(b"\n", start)
            stop = len(chunk) if end < 0 else end
            if len(self._pending) + stop - start > self._max:
                self._pending.clear()
                raise ProtocolError("frame_too_large", "The frame is too large.")
            self._pending += chunk[start:stop]
            if end < 0:
                return
            line = bytes(self._pending)
            self._pending.clear()
            if line.endswith(b"\r"):
                line = line[:-1]
            if line:
                yield line
            start = end + 1
