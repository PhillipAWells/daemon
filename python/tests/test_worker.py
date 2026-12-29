import json
import os
import subprocess
import sys
import time
import unittest
from pathlib import Path

from pawells_daemon import RequestError, __version__

ROOT = Path(__file__).resolve().parents[2]
WORKER = ROOT / "testdata" / "workers" / "conformance_worker.py"


def request(ident, method, params=None):
    return json.dumps({"v": 1, "type": "request", "id": ident, "method": method, "params": params}) + "\n"


class WorkerProcess(unittest.TestCase):
    def start(self, **env):
        process = subprocess.Popen(
            [sys.executable, str(WORKER)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env={**os.environ, "PYTHONPATH": str(ROOT / "python" / "src"), "PYTHONDONTWRITEBYTECODE": "1", **env},
        )
        self.addCleanup(self.stop, process)
        return process

    def stop(self, process):
        process.kill()
        process.wait()
        for stream in (process.stdin, process.stdout, process.stderr):
            try:
                stream.close()
            except OSError:
                pass

    def run_worker(self, data, **env):
        process = self.start(**env)
        out, err = process.communicate(data.encode() if isinstance(data, str) else data, timeout=30)
        return process.returncode, [json.loads(line) for line in out.splitlines()], err.decode("utf-8", "replace")

    def test_serves_requests_and_keeps_noise_off_the_protocol(self):
        status, frames, err = self.run_worker(request("1", "print_noise", [1]) + request("2", "echo", "a\u2028b"))
        self.assertEqual(status, 0)
        self.assertEqual(frames[0]["type"], "ready")
        self.assertEqual(frames[0]["helper"], __version__)
        self.assertEqual([frame["result"] for frame in frames[1:]], [[1], "a\u2028b"])
        for source in ("print", "sys.stdout", "sys.__stdout__", "fd 1", "a child process"):
            self.assertIn(f"noise from {source}", err)

    def test_errors(self):
        data = (
            request("1", "nope")
            + request("2", "raise", {"message": "x" * 2000})
            + request("3", "raise_request_error", {"a": 1})
            + request("4", "bad_result")
            + request("5", "big", {"size": 5000})
        )
        _, frames, err = self.run_worker(data, PAWELLS_DAEMON_MAX_FRAME_BYTES="4000")
        errors = {frame["id"]: frame["error"] for frame in frames[1:]}
        self.assertEqual(errors["1"]["code"], "unknown_method")
        self.assertEqual(errors["2"]["code"], "internal")
        self.assertEqual(len(errors["2"]["message"]), 1000)
        self.assertIn("Traceback", err)
        self.assertEqual(errors["3"], {"code": "not_allowed", "message": "Not allowed.", "data": {"a": 1}})
        self.assertEqual(errors["4"]["code"], "encode_error")
        self.assertEqual(errors["5"]["code"], "frame_too_large")

    def test_bad_frames_are_fatal(self):
        for data, code in (
            ("nonsense\n", "invalid_json"),
            ('{"v":1,"type":"ready","python":"3","helper":"1"}\n', "invalid_message"),
            ("x" * 200 + "\n", "frame_too_large"),
        ):
            with self.subTest(code):
                status, frames, _ = self.run_worker(data, PAWELLS_DAEMON_MAX_FRAME_BYTES="128")
                self.assertEqual(status, 1)
                self.assertEqual((frames[-1]["type"], frames[-1]["error"]["code"]), ("fatal", code))

    def test_missing_dependency(self):
        status, frames, _ = self.run_worker("", CONFORMANCE_REQUIRES="no-such-distribution-xyz")
        self.assertEqual(status, 1)
        self.assertEqual([frame["type"] for frame in frames], ["fatal"])
        self.assertEqual(frames[0]["error"]["code"], "dependency_missing")

    def test_end_of_file_does_not_wait_for_a_sleeping_handler(self):
        process = self.start()
        process.stdout.readline()
        process.stdin.write(request("1", "sleep", {"ms": 30000}).encode())
        process.stdin.flush()
        started = time.monotonic()
        process.stdin.close()
        self.assertEqual(process.wait(timeout=10), 0)
        self.assertLess(time.monotonic() - started, 3.5)


class RequestErrorTest(unittest.TestCase):
    def test_rejects_an_invalid_code(self):
        with self.assertRaises(ValueError):
            RequestError("Bad Code", "x")


if __name__ == "__main__":
    unittest.main()
