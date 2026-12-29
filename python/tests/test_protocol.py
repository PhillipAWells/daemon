import base64
import json
import tracemalloc
import unittest
from pathlib import Path

from pawells_daemon._protocol import LineSplitter, ProtocolError, decode_frame, encode_frame

VECTORS = Path(__file__).resolve().parents[2] / "testdata" / "vectors"


def load(name):
    return json.loads((VECTORS / name).read_text(encoding="utf-8"))


class DecodeVectors(unittest.TestCase):
    def test_decode(self):
        for case in load("protocol.json")["decode"]:
            with self.subTest(case["name"]):
                line = case["line"].encode("utf-8") if "line" in case else base64.b64decode(case["lineBase64"])
                if "error" in case:
                    with self.assertRaises(ProtocolError) as caught:
                        decode_frame(line)
                    self.assertEqual(caught.exception.code, case["error"])
                else:
                    self.assertEqual(decode_frame(line), case["message"])


class EncodeVectors(unittest.TestCase):
    def test_encode(self):
        for case in load("protocol.json")["encode"]:
            with self.subTest(case["name"]):
                if "error" in case:
                    with self.assertRaises(ProtocolError) as caught:
                        encode_frame(case["message"])
                    self.assertEqual(caught.exception.code, case["error"])
                else:
                    self.assertEqual(decode_frame(encode_frame(case["message"])), case["message"])

    def test_values_the_vectors_cannot_hold(self):
        circular = []
        circular.append(circular)
        for value in (float("nan"), float("inf"), "\ud800", {"\udc00": 1}, {1: 2}, b"x", object(), circular):
            with self.subTest(type(value).__name__):
                with self.assertRaises(ProtocolError) as caught:
                    encode_frame({"v": 1, "type": "response", "id": "1", "result": value})
                self.assertEqual(caught.exception.code, "encode_error")

    def test_size_limit(self):
        message = {"v": 1, "type": "response", "id": "1", "result": "x" * 100}
        with self.assertRaises(ProtocolError) as caught:
            encode_frame(message, 64)
        self.assertEqual(caught.exception.code, "frame_too_large")


class DecodeMemory(unittest.TestCase):
    def test_escape_heavy_frame(self):
        count = 500_000
        line = b'{"v":1,"type":"response","id":"1","result":"' + rb"\n" * count + b'"}'
        tracemalloc.start()
        try:
            message = decode_frame(line)
            _, peak = tracemalloc.get_traced_memory()
        finally:
            tracemalloc.stop()
        self.assertEqual(message["result"], "\n" * count)
        # The text and the result take a few bytes per input byte; backtracking state takes over 70.
        self.assertLess(peak, 8 * len(line))


class FramingVectors(unittest.TestCase):
    def test_framing(self):
        for case in load("framing.json"):
            with self.subTest(case["name"]):
                splitter = LineSplitter(case["maxFrameBytes"])
                frames = []
                error = None
                try:
                    for chunk in case["chunksBase64"]:
                        for line in splitter.push(base64.b64decode(chunk)):
                            frames.append(line.decode("utf-8"))
                except ProtocolError as caught:
                    error = caught.code
                self.assertEqual(frames, case["frames"])
                self.assertEqual(error, case.get("error"))


if __name__ == "__main__":
    unittest.main()
