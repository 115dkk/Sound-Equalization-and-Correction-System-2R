"""Unit tests for the shared HTTP retry helper."""
from __future__ import annotations

import io
import tempfile
import time
import unittest
from pathlib import Path
import urllib.error

import _http as http


def http_error(code, headers=None):
    return urllib.error.HTTPError(
        "https://api.example.test", code, "refused", headers or {}, io.BytesIO(),
    )


class StrictJsonTests(unittest.TestCase):
    def test_a_repeated_key_is_refused_at_any_depth(self):
        for raw in (b'{"head": "a", "head": "b"}', b'{"files": [{"path": "a", "path": "b"}]}'):
            with self.subTest(raw=raw), self.assertRaisesRegex(ValueError, "Duplicate JSON key"):
                http.strict_json(raw)

    def test_nan_and_infinity_are_refused(self):
        for raw in (b"NaN", b'{"line": Infinity}', b"[1, -Infinity]"):
            with self.subTest(raw=raw), self.assertRaisesRegex(ValueError, "Non-finite JSON constant"):
                http.strict_json(raw)

    def test_ordinary_json_is_read_as_it_is(self):
        raw = '{"name": "소리", "values": [1, -2.5, null, true], "nested": {"name": ""}}'
        value = {"name": "소리", "values": [1, -2.5, None, True], "nested": {"name": ""}}
        self.assertEqual(http.strict_json(raw.encode()), value)
        self.assertEqual(http.strict_json(raw), value)


class RetryDelayTests(unittest.TestCase):
    def test_spent_rate_limit_waits_for_its_reset(self):
        reset = str(int(time.time()) + 30)
        error = http_error(403, {"x-ratelimit-remaining": "0", "x-ratelimit-reset": reset})
        self.assertGreaterEqual(http.retry_delay(error, 0), 29)
        far = http_error(403, {"x-ratelimit-remaining": "0", "x-ratelimit-reset": str(int(time.time()) + 600)})
        with self.assertRaises(urllib.error.HTTPError):
            http.retry_delay(far, 0)

    def test_a_server_error_with_requests_left_is_retried(self):
        # GitHub sends the window's reset time with nearly every answer; only
        # a spent window waits for it.
        far = str(int(time.time()) + 600)
        error = http_error(503, {"x-ratelimit-remaining": "100", "x-ratelimit-reset": far})
        self.assertEqual(http.retry_delay(error, 2), 4.0)
        error = http_error(403, {"x-ratelimit-remaining": "100", "x-ratelimit-reset": far, "Retry-After": "1"})
        self.assertEqual(http.retry_delay(error, 0), 1.0)


class RetryTests(unittest.TestCase):
    def test_retryable_failure_stops_at_attempt_limit_without_final_sleep(self):
        calls = []
        sleeps = []
        error = OSError("offline")

        def operation():
            calls.append(len(calls))
            raise error

        with self.assertRaises(OSError) as raised:
            http.retry(
                operation,
                retryable=lambda candidate: candidate is error,
                attempts=3,
                delay=lambda _error, attempt: float(attempt + 10),
                sleep=sleeps.append,
            )
        self.assertIs(raised.exception, error)
        self.assertEqual(len(calls), 3)
        self.assertEqual(sleeps, [10.0, 11.0])

    def test_non_retryable_failure_is_raised_at_once(self):
        calls = []
        sleeps = []

        def operation():
            calls.append(1)
            raise ValueError("invalid")

        with self.assertRaisesRegex(ValueError, "invalid"):
            http.retry(
                operation,
                retryable=lambda _error: False,
                attempts=4,
                sleep=sleeps.append,
            )
        self.assertEqual(calls, [1])
        self.assertEqual(sleeps, [])

    def test_retryable_failure_can_recover(self):
        calls = []
        sleeps = []

        def operation():
            calls.append(1)
            if len(calls) < 3:
                raise ConnectionError("dropped")
            return "ok"

        self.assertEqual(
            http.retry(
                operation,
                retryable=lambda error: isinstance(error, ConnectionError),
                attempts=4,
                delay=lambda _error, attempt: float(2 ** attempt),
                sleep=sleeps.append,
            ),
            "ok",
        )
        self.assertEqual(len(calls), 3)
        self.assertEqual(sleeps, [1.0, 2.0])


class FetchFileTests(unittest.TestCase):
    def test_404_is_not_retried(self):
        calls = []
        sleeps = []
        error = urllib.error.HTTPError(
            "https://example.test/missing", 404, "missing", {}, io.BytesIO(),
        )

        def opener(_request):
            calls.append(1)
            raise error

        with tempfile.TemporaryDirectory() as temporary, self.assertRaises(http.FetchError):
            http.fetch_file(
                "https://example.test/missing",
                "0" * 64,
                Path(temporary) / "missing",
                opener=opener,
                sleeper=sleeps.append,
            )
        self.assertEqual(calls, [1])
        self.assertEqual(sleeps, [])


if __name__ == "__main__":
    unittest.main()
