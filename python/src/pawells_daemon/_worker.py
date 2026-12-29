"""The worker runtime: stdio ownership, method registry and request pool."""

from __future__ import annotations

import importlib.metadata
import os
import platform
import queue
import sys
import threading
import time
import traceback
from typing import Any, Callable, Iterable

from ._protocol import (
    CODE_PATTERN,
    DEFAULT_MAX_FRAME_BYTES,
    METHOD_PATTERN,
    LineSplitter,
    ProtocolError,
    decode_frame,
    encode_frame,
)

_DRAIN_SECONDS = 2.0
_MAX_ERROR_CHARS = 1000


class RequestError(Exception):
    """Raise from a handler to send ``code``, ``message`` and ``data`` to the host."""

    def __init__(self, code: str, message: str, data: Any = None) -> None:
        if not isinstance(code, str) or not CODE_PATTERN.fullmatch(code):
            raise ValueError("code must match ^[a-z][a-z0-9_]{0,63}$")
        super().__init__(message)
        self.code = code
        self.message = str(message)
        self.data = data


def _claim_stdio() -> tuple[int, int]:
    """Moves the protocol to private descriptors; fd 0 becomes empty and fd 1 goes to stderr."""
    # Text already buffered belongs to the real stdout, where the host reports it.
    if sys.stdout is not None:
        sys.stdout.flush()
    protocol_in = os.dup(0)
    protocol_out = os.dup(1)
    if sys.platform == "win32":
        import msvcrt

        msvcrt.setmode(protocol_in, os.O_BINARY)
        msvcrt.setmode(protocol_out, os.O_BINARY)
    null = os.open(os.devnull, os.O_RDONLY)
    os.dup2(null, 0)
    os.close(null)
    os.dup2(2, 1)
    if sys.stdout is not None:
        sys.stdout.reconfigure(line_buffering=True)
    return protocol_in, protocol_out


def _max_frame_bytes() -> int:
    try:
        value = int(os.environ.get("PAWELLS_DAEMON_MAX_FRAME_BYTES", ""))
    except ValueError:
        return DEFAULT_MAX_FRAME_BYTES
    return value if value > 0 else DEFAULT_MAX_FRAME_BYTES


def _describe(error: BaseException) -> str:
    try:
        text = f"{type(error).__name__}: {error}"
    except Exception:
        text = type(error).__name__
    return text[:_MAX_ERROR_CHARS].encode("utf-8", "replace").decode("utf-8")


class Worker:
    """Serves requests from the host. Create it before importing libraries that print."""

    _claimed = False

    def __init__(self, max_workers: int = 1, requires: Iterable[str] = ()) -> None:
        if max_workers < 1:
            raise ValueError("max_workers must be at least 1")
        if Worker._claimed:
            raise RuntimeError("only one Worker can be created in a process")
        self._max_workers = max_workers
        self._requires = tuple(requires)
        self._methods: dict[str, Callable[[Any], Any]] = {}
        self._max_frame_bytes = _max_frame_bytes()
        self._write_lock = threading.Lock()
        self._queue: queue.Queue[dict[str, Any] | None] = queue.Queue()
        self._input, self._output = _claim_stdio()
        Worker._claimed = True

    def method(self, name: str) -> Callable[[Callable[[Any], Any]], Callable[[Any], Any]]:
        """Registers the decorated function, called with the request's ``params``."""
        if not METHOD_PATTERN.fullmatch(name):
            raise ValueError("invalid method name")
        if name in self._methods:
            raise ValueError(f"method already registered: {name}")

        def register(handler: Callable[[Any], Any]) -> Callable[[Any], Any]:
            self._methods[name] = handler
            return handler

        return register

    def run(self) -> None:
        """Serves until stdin ends, then exits the process. Does not return."""
        self._check_requirements()
        self._send({"v": 1, "type": "ready", "python": platform.python_version(), "helper": _version()})
        threads = [threading.Thread(target=self._serve, daemon=True) for _ in range(self._max_workers)]
        for thread in threads:
            thread.start()
        splitter = LineSplitter(self._max_frame_bytes)
        try:
            while chunk := os.read(self._input, 65536):
                for line in splitter.push(chunk):
                    message = decode_frame(line)
                    if message["type"] != "request":
                        raise ProtocolError("invalid_message", "The host may send requests only.")
                    self._queue.put(message)
        except ProtocolError as error:
            self._fatal(error.code, error.message)
        for _ in threads:
            self._queue.put(None)
        deadline = time.monotonic() + _DRAIN_SECONDS
        for thread in threads:
            thread.join(max(0.0, deadline - time.monotonic()))
        _exit(0)

    def _check_requirements(self) -> None:
        for name in self._requires:
            try:
                importlib.metadata.version(name)
            except importlib.metadata.PackageNotFoundError:
                self._fatal("dependency_missing", f"Missing dependency: {name}")

    def _fatal(self, code: str, message: str) -> None:
        self._send({"v": 1, "type": "fatal", "error": {"code": code, "message": message}})
        _exit(1)

    def _serve(self) -> None:
        while (request := self._queue.get()) is not None:
            self._handle(request)

    def _handle(self, request: dict[str, Any]) -> None:
        ident = request["id"]
        handler = self._methods.get(request["method"])
        if handler is None:
            self._reply_error(ident, "unknown_method", "Unknown method.")
            return
        try:
            result = handler(request.get("params"))
        except RequestError as error:
            self._reply_error(ident, error.code, error.message, error.data)
            return
        except BaseException as error:
            traceback.print_exc(file=sys.stderr)
            self._reply_error(ident, "internal", _describe(error))
            return
        try:
            self._send({"v": 1, "type": "response", "id": ident, "result": result})
        except ProtocolError as error:
            self._reply_error(ident, error.code, error.message)

    def _reply_error(self, ident: str, code: str, message: str, data: Any = None) -> None:
        error = {"code": code, "message": message}
        if data is not None:
            error["data"] = data
        try:
            self._send({"v": 1, "type": "response", "id": ident, "error": error})
        except ProtocolError as failure:
            fallback = {"code": failure.code, "message": failure.message}
            try:
                self._send({"v": 1, "type": "response", "id": ident, "error": fallback})
            except ProtocolError:
                # The limit is too small for any reply; the host's timeout applies.
                traceback.print_exc(file=sys.stderr)

    def _send(self, message: dict[str, Any]) -> None:
        data = memoryview(encode_frame(message, self._max_frame_bytes) + b"\n")
        with self._write_lock:
            try:
                while data:
                    data = data[os.write(self._output, data) :]
            except OSError:
                _exit(1)


def _version() -> str:
    from . import __version__

    return __version__


def _exit(status: int) -> None:
    """Exits without waiting for handler threads."""
    for stream in (sys.stdout, sys.stderr):
        try:
            stream.flush()
        except Exception:
            pass
    os._exit(status)
