"""Client bindings against a loopback HTTP/WebSocket protocol fixture."""

import base64
import contextlib
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import subprocess
import sys
import threading

import pytest

import secs2r


@pytest.fixture
def local_api():
    state = {"jobs": [], "terminal": None, "status": {}, "answer": None}
    status_sent = threading.Event()

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *_):
            pass

        def answer(self, value):
            body = json.dumps(value).encode()
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            self.wfile.flush()

        def do_POST(self):
            assert self.path == "/v1/call"
            self.rfile.read(int(self.headers["Content-Length"]))
            self.answer(state["answer"])

        def do_GET(self):
            assert self.headers["Authorization"] == "Bearer test"
            if self.path == "/v1/status":
                self.answer({
                    "api": 1, "app_name": "test", "app_version": "test",
                    "library_version": "test", "jobs": state["jobs"], **state["status"],
                })
                status_sent.set()
                return
            assert self.path == "/v1/events"
            key = self.headers["Sec-WebSocket-Key"].encode()
            accept = base64.b64encode(hashlib.sha1(
                key + b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
            ).digest()).decode()
            self.send_response(101)
            self.send_header("Upgrade", "websocket")
            self.send_header("Connection", "Upgrade")
            self.send_header("Sec-WebSocket-Accept", accept)
            self.end_headers()
            assert status_sent.wait(5)
            if state["terminal"] is not None:
                payload = json.dumps({"kind": "job", "event": state["terminal"]}).encode()
                header = (bytes((0x81, len(payload))) if len(payload) < 126
                          else b"\x81\x7e" + len(payload).to_bytes(2, "big"))
                self.wfile.write(header + payload)
                self.wfile.flush()
            self.connection.settimeout(5)
            try:
                while self.connection.recv(4096):
                    pass
            except ConnectionError:
                pass

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    state["port"] = server.server_port
    worker = threading.Thread(target=server.serve_forever)
    worker.start()
    try:
        yield secs2r.Client(port=server.server_port, token="test"), state
    finally:
        server.shutdown()
        server.server_close()
        worker.join(timeout=5)
        assert not worker.is_alive()


def snapshot(status="running"):
    return {"job": 7, "kind": "export", "status": status,
            "cancellable": True, "progress": None, "error": None}


def test_client_wait_job_returns_the_terminal_event(local_api):
    client, state = local_api
    state["jobs"] = [snapshot()]
    state["terminal"] = {"event": "finished", "job": 7, "status": "succeeded",
                         "result": None, "error": None}
    assert client.wait_job(7, 2.0) == state["terminal"]


def test_client_wait_job_returns_a_retained_terminal_snapshot(local_api):
    client, state = local_api
    state["jobs"] = [snapshot("succeeded")]
    assert client.wait_job(7, 2.0) == {
        "event": "finished", "job": 7, "status": "succeeded", "result": None, "error": None,
    }


@pytest.mark.parametrize("known,timeout,code", [
    (False, 0.02, "job_not_found"),
    # Any finite number of seconds is a timeout, even one no clock can reach.
    (False, 1e19, "job_not_found"),
    (True, 0.02, "timeout"),
])
def test_client_wait_job_preserves_wire_error_fields(local_api, known, timeout, code):
    client, state = local_api
    state["jobs"] = [snapshot()] if known else []
    with pytest.raises(secs2r.SecsError) as raised:
        client.wait_job(7, timeout)
    error = raised.value
    assert error.code == code
    assert error.message == f"{code}: job 7"
    assert error.detail == "job 7"
    assert error.params == {}
    assert error.retryable is False
    # The package made this error; no application sent it.
    assert error.raw is None


# In a process of its own: an interrupt that comes too late would end the test run.
def test_keyboard_interrupt_reaches_client_wait_job_td278(local_api):
    _, state = local_api
    state["jobs"] = [snapshot()]
    script = """if True:
        import _thread, sys, threading, time, secs2r
        client = secs2r.Client(port=int(sys.argv[1]), token="test")
        threading.Timer(0.2, _thread.interrupt_main).start()
        started = time.monotonic()
        try:
            client.wait_job(7, 2.0)
        except KeyboardInterrupt:
            assert time.monotonic() - started < 1
        else:
            raise AssertionError("KeyboardInterrupt must propagate")
    """
    result = subprocess.run([sys.executable, "-c", script, str(state["port"])],
                            capture_output=True, text=True, timeout=10)
    assert result.returncode == 0, result.stdout + result.stderr


@pytest.mark.parametrize("timeout", [-1.0, float("nan"), float("inf")])
def test_client_wait_job_rejects_invalid_timeout_before_connecting(timeout):
    with pytest.raises(ValueError):
        secs2r.Client(port=0, token="test").wait_job(7, timeout)


# An app updates itself and a pip package does not, so the two are often of
# different versions. Everything the app says must reach the caller as it was
# sent (audit #266 TD-271).
def test_client_passes_on_what_another_app_version_answers(local_api):
    client, state = local_api
    data = {"method": "results", "data": {"new": [1, 2.5], "calibration": {
        "notes": [{"code": "from_the_future", "hz": 41.5}]}}}
    state["answer"] = {"ok": True, "data": data}
    assert client.call({"method": "results"}) == data

    state["status"] = {"results": data["data"], "uptime_s": 7}
    status = client.status()
    assert status["results"] == data["data"]
    assert status["uptime_s"] == 7

    for code in ("quota_exceeded", "job_busy"):
        error = {"code": code, "detail": "too many rooms", "retryable": True,
                 "params": {"limit": "3", "jobs": [7, 8]}, "retry_after_ms": 500}
        state["answer"] = {"ok": False, "error": error}
        with pytest.raises(secs2r.SecsError) as raised:
            client.call({"method": "bootstrap"})
        assert raised.value.code == code
        assert raised.value.params == {"limit": "3", "jobs": "[7,8]"}
        assert raised.value.retryable is True
        assert raised.value.raw == error


def test_client_wait_job_passes_on_a_result_of_another_app_version(local_api):
    client, state = local_api
    state["jobs"] = [{"job": 1, "kind": "telepathy", "status": "pondering"}, snapshot()]
    state["terminal"] = {"event": "finished", "job": 7, "status": "succeeded",
                         "result": {"kind": "hologram", "data": {}}, "error": None, "took_ms": 5}
    assert client.wait_job(7, 2.0) == state["terminal"]


def test_client_events_pass_on_what_another_app_version_sends(local_api):
    client, state = local_api
    state["terminal"] = {"event": "paused", "job": 7, "why": "lunch"}
    client.status()
    with contextlib.closing(client.events(timeout=2)) as events:
        assert next(events) == {"kind": "job", "event": state["terminal"]}
