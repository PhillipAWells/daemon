"""Worker used by the host and helper tests. Behaviour switches are CONFORMANCE_* variables."""

import os
import subprocess
import sys
import time

if os.environ.get("CONFORMANCE_GARBAGE"):
    # Stray output before the helper claims stdio reaches the host and is fatal.
    print("garbage before the worker", flush=True)

from pawells_daemon import RequestError, Worker

worker = Worker(
    max_workers=int(os.environ.get("CONFORMANCE_MAX_WORKERS", "1")),
    requires=[name for name in os.environ.get("CONFORMANCE_REQUIRES", "").split(",") if name],
)


@worker.method("echo")
def echo(params):
    return params


@worker.method("sleep")
def sleep(params):
    time.sleep(params["ms"] / 1000)
    return params["ms"]


@worker.method("raise")
def raise_exception(params):
    raise ValueError(params["message"])


@worker.method("raise_request_error")
def raise_request_error(params):
    raise RequestError("not_allowed", "Not allowed.", params)


@worker.method("print_noise")
def print_noise(params):
    print("noise from print")
    sys.stdout.write("noise from sys.stdout\n")
    sys.__stdout__.write("noise from sys.__stdout__\n")
    os.write(1, b"noise from fd 1\n")
    subprocess.run([sys.executable, "-c", "print('noise from a child process')"], check=True)
    return params


@worker.method("exit")
def exit_process(params):
    os._exit(params["code"])


@worker.method("spawn_child")
def spawn_child(params):
    return subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"]).pid


@worker.method("big")
def big(params):
    return "x" * params["size"]


@worker.method("bad_result")
def bad_result(params):
    return float("nan")


@worker.method("env")
def env(params):
    return dict(os.environ)


time.sleep(int(os.environ.get("CONFORMANCE_START_DELAY_MS", "0")) / 1000)
worker.run()
