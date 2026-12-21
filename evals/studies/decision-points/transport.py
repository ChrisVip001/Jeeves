"""One HTTPS session per public evaluation. Only connection setup is repeatable."""

from http.client import HTTPException, HTTPSConnection
import select
import socket
import ssl
import time


def remaining(deadline):
    seconds = deadline - time.monotonic()
    if seconds <= 0:
        raise TimeoutError("evaluation deadline")
    return seconds


def transient(error):
    if isinstance(error, socket.gaierror):
        return error.errno == socket.EAI_AGAIN
    return isinstance(
        error,
        (TimeoutError, ConnectionResetError, ConnectionAbortedError, BrokenPipeError, ssl.SSLEOFError),
    )


class FlashTransport:
    """Serial use within one trial. Supply credentials per request. No redirects or request replay."""

    def __init__(self):
        self.conn = None

    def close(self):
        if self.conn is not None:
            self.conn.close()
            self.conn = None

    def _ready(self):
        sock = self.conn.sock if self.conn else None
        if sock is None:
            return False
        # A fully drained, idle HTTP/1.1 connection has no pending application data.
        # A readable idle socket can also signal a peer close.
        try:
            readable, _, errors = select.select([sock], [], [sock], 0)
            return not (readable or errors or sock.pending())
        except (OSError, ValueError):
            return False

    def connect(self, deadline, event):
        event.update(stage="connect", sent=False, reused=False, setup=[])
        if self._ready():
            event["reused"] = True
            return
        self.close()
        for attempt in range(3):
            if attempt:
                delay = 0.2 * attempt
                if remaining(deadline) <= delay:
                    raise TimeoutError("evaluation deadline")
                time.sleep(delay)
            timeout = min(8, remaining(deadline))
            start = time.monotonic()
            conn = HTTPSConnection("api.deepseek.com", timeout=timeout)
            # request() must never silently connect after the explicit setup boundary.
            conn.auto_open = False
            setup = {}
            try:
                conn.connect()
            except OSError as exc:
                conn.close()
                setup["error"] = type(exc).__name__
                if not transient(exc) or attempt == 2:
                    raise
            else:
                self.conn = conn
                return
            finally:
                setup["ms"] = round(1000 * (time.monotonic() - start))
                event["setup"].append(setup)

    def post(self, wire, secret, deadline, event):
        """The caller enforces task, model and token limits before calling this method."""
        if not isinstance(wire, bytes) or not isinstance(secret, bytes) or not secret:
            raise ValueError("expected request bytes and a credential")
        if b"\n" in secret or b"\r" in secret:
            raise ValueError("invalid credential")
        headers = {"Authorization": "Bearer " + secret.decode("ascii"), "Content-Type": "application/json"}
        started = time.monotonic()
        def elapsed_ms():
            return round((time.monotonic() - started) * 1000, 3)
        try:
            self.connect(deadline, event)
            self.conn.sock.settimeout(min(119, remaining(deadline)))
            # Conservatively treat even a partial header write as a possible submission.
            event.update(stage="send", sent=True)
            self.conn.request("POST", "/chat/completions", body=wire, headers=headers)
            event["stage"] = "headers"
            self.conn.sock.settimeout(min(119, remaining(deadline)))
            response = self.conn.getresponse()
            event["headers_ms"] = elapsed_ms()
            event["status"] = response.status
            if response.status != 200:
                raise HTTPException(f"provider_{response.status}")
            event["stage"] = "body"
            if self.conn.sock is not None:
                self.conn.sock.settimeout(min(119, remaining(deadline)))
            # A buffered JSON endpoint provides a body arrival time, not a
            # generated-token timestamp. Do not change the inference protocol.
            first = response.read(1)
            event["first_byte_ms"] = elapsed_ms()
            body = first + response.read()
            event["last_byte_ms"] = elapsed_ms()
            if response.will_close:
                self.close()
            event["stage"] = "received"
            return body
        except BaseException:
            self.close()
            raise
