"""Client bindings against a loopback HTTP/WebSocket protocol fixture."""

import base64
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import threading

import pytest

import secs2r


@pytest.fixture
def local_api():
    state = {"jobs": [], "terminal": None}
    status_sent = threading.Event()

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *_):
            pass

        def do_GET(self):
            assert self.headers["Authorization"] == "Bearer test"
            if self.path == "/v1/status":
                body = json.dumps({
                    "api": 1, "app_name": "test", "app_version": "test",
                    "library_version": "test", "jobs": state["jobs"],
                }).encode()
                self.send_response(200)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
                self.wfile.flush()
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


@pytest.mark.parametrize("known,code", [(False, "job_not_found"), (True, "timeout")])
def test_client_wait_job_preserves_wire_error_fields(local_api, known, code):
    client, state = local_api
    state["jobs"] = [snapshot()] if known else []
    with pytest.raises(secs2r.SecsError) as raised:
        client.wait_job(7, 0.02)
    error = raised.value
    assert error.code == code
    assert error.message == f"{code}: job 7"
    assert error.detail == "job 7"
    assert error.params == {}
    assert error.retryable is False


@pytest.mark.parametrize("timeout", [-1.0, float("nan"), float("inf")])
def test_client_wait_job_rejects_invalid_timeout_before_connecting(timeout):
    with pytest.raises(ValueError):
        secs2r.Client(port=0, token="test").wait_job(7, timeout)
