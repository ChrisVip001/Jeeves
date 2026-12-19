"""Optional loopback fault test. Requires the openssl executable. No provider access."""

from http.client import HTTPSConnection, HTTPException
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
import ssl
import subprocess
import tempfile
from threading import Thread
import time
from unittest.mock import patch

from report import require, rows
from transport import FlashTransport


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def do_POST(self):
        item = self.rfile.read(int(self.headers["Content-Length"]))
        self.server.seen.append(int(item))
        mode = self.server.mode
        if mode == "headers":
            self.close_connection = True
            return
        self.send_response(401 if mode == "auth" else 200)
        self.send_header("Content-Length", {"auth": "0", "body": "9"}.get(mode, "2"))
        # Do not wait for another request after an expected authentication stop.
        if mode in ("auth", "close", "body") or int(item) == self.server.last:
            self.send_header("Connection", "close")
        self.end_headers()
        if mode != "auth":
            self.wfile.write(b"OK")


class Server(HTTPServer):
    def handle_error(self, request, client_address):
        self.failed = True
        super().handle_error(request, client_address)

    def get_request(self):
        peer, address = super().get_request()
        self.connections += 1
        if self.connections in self.drop:
            peer.close()
            raise OSError("scripted close before handshake")
        peer.settimeout(5)
        return self.context.wrap_socket(peer, server_side=True), address


def exercise(server, client, mode, count, drop=()):
    with Server(("127.0.0.1", 0), Handler) as local:
        local.context, local.mode, local.drop = server, mode, drop
        local.connections, local.seen = 0, []
        local.last, local.failed = count, False

        def dial(host, timeout):
            require(host == "api.deepseek.com", "unexpected destination")
            return HTTPSConnection("127.0.0.1", local.server_port, context=client, timeout=timeout)

        worker = Thread(target=local.serve_forever, args=(0.02,), daemon=True)
        worker.start()
        session = FlashTransport()
        events, failed = [], []
        try:
            with patch("transport.HTTPSConnection", side_effect=dial):
                for i in range(1, count + 1):
                    event = dict(item=i)
                    events.append(event)
                    data = str(i).encode()
                    try:
                        if mode == "fresh":
                            # Reference policy only. One new connection, no setup retries.
                            conn = dial("api.deepseek.com", 5)
                            try:
                                event.update(stage="connect", sent=False)
                                conn.connect()
                                event.update(stage="send", sent=True)
                                conn.request("POST", "/chat/completions", data)
                                out = conn.getresponse().read()
                            finally:
                                conn.close()
                        else:
                            out = session.post(data, b"loopback", time.monotonic() + 5, event)
                        require(out == b"OK", "unexpected response")
                    except (OSError, HTTPException):
                        failed.append(event["stage"])
        finally:
            session.close()
            local.shutdown()
            worker.join()
        sent = [e["item"] for e in events if e["sent"]]
        require(not local.failed, f"unexpected server error in {mode}")
        require(local.seen == sent and len(set(sent)) == len(sent), "unexpected submission or replay")
        results = (count - len(failed), local.connections, sum(bool(e.get("reused")) for e in events))
        print(mode, "received, connections, reused", results, "submissions", len(sent))
        return results, failed


def check():
    probes = rows("evidence/probes")
    drops = {int(p["ordinal"]) for p in probes if p["status"] == "SSLEOFError"}
    require((len(probes), len(drops)) == (40, 11), "historical sample changed")
    with tempfile.TemporaryDirectory() as directory:
        cert, key = [str(Path(directory) / name) for name in ("cert.pem", "key.pem")]
        subprocess.run(
            ["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=localhost",
             "-addext", "subjectAltName=IP:127.0.0.1", "-days", "1", "-keyout", key, "-out", cert],
            check=True, capture_output=True,
        )
        server = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        server.load_cert_chain(cert, key)
        trusted = ssl.create_default_context(cafile=cert)
        # These are connection ordinals, not a reconstruction of historical packet loss.
        for mode, expected in (("fresh", (29, 40, 0)), ("session", (40, 3, 39))):
            actual, failures = exercise(server, trusted, mode, 40, drops)
            require(actual == expected and set(failures) <= {"connect"}, mode)
        for mode, stage in (("headers", "headers"), ("body", "body"), ("auth", "headers")):
            require(exercise(server, trusted, mode, 1) == ((0, 1, 0), [stage]), mode)
        require(exercise(server, trusted, "close", 3) == ((3, 3, 0), []), "peer close")
        require(exercise(server, trusted, "outage", 1, {1, 2, 3}) == ((0, 3, 0), ["connect"]), "outage")
        untrusted = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        require(exercise(server, untrusted, "untrusted", 1) == ((0, 1, 0), ["connect"]), "certificate")


if __name__ == "__main__":
    check()
