"""No network sockets. Simulate failures at each boundary of a metered call."""

from contextlib import ExitStack
from http.client import HTTPException, IncompleteRead, RemoteDisconnected
import json
import socket
import ssl
import time
import unittest
from unittest.mock import Mock, patch

from transport import FlashTransport


def connection(status=200, close=False):
    c = Mock()
    c.sock.pending.return_value = 0
    response = c.getresponse.return_value
    response.status = status
    response.will_close = close
    response.read.side_effect = lambda n=None: b"r" if n == 1 else b"esponse"
    return c


class Transport(unittest.TestCase):
    def setUp(self):
        self.client = FlashTransport()
        self.addCleanup(self.client.close)
        patches = ExitStack()
        self.addCleanup(patches.close)
        self.factory = patches.enter_context(patch("transport.HTTPSConnection"))
        self.poll = patches.enter_context(patch("transport.select.select", return_value=([], [], [])))
        self.pause = patches.enter_context(patch("transport.time.sleep"))

    def send(self, event):
        return self.client.post(b"opaque request", b"fixture", time.monotonic() + 30, event)

    def test_only_setup_can_be_repeated(self):
        first, second, ok = connection(), connection(), connection()
        first.connect.side_effect = ssl.SSLEOFError()
        second.connect.side_effect = socket.gaierror(socket.EAI_AGAIN, "temporary")
        self.factory.side_effect = [first, second, ok]
        event = {}
        self.assertEqual(self.send(event), b"response")
        self.assertEqual([x.get("error") for x in event["setup"]], ["SSLEOFError", "gaierror", None])
        self.assertEqual(event["stage"], "received")
        self.assertLessEqual(event["headers_ms"], event["first_byte_ms"])
        self.assertLessEqual(event["first_byte_ms"], event["last_byte_ms"])
        for failed in (first, second):
            failed.request.assert_not_called()
            failed.close.assert_called_once()
        self.assertFalse(ok.auto_open)
        ok.request.assert_called_once_with(
            "POST", "/chat/completions", body=b"opaque request",
            headers={"Authorization": "Bearer fixture", "Content-Type": "application/json"},
        )
        self.assertNotIn("opaque", json.dumps(event))
        self.assertNotIn("fixture", json.dumps(event))

    def test_reuse_and_both_kinds_of_close(self):
        first, second, third = connection(), connection(close=True), connection()
        self.factory.side_effect = [first, second, third]
        self.send({})
        e = {}
        self.send(e)
        self.assertTrue(e["reused"])
        self.assertEqual(e["setup"], [])
        first.connect.assert_called_once()
        self.assertEqual(first.request.call_count, 2)
        self.poll.return_value = ([first.sock], [], [])
        self.send({})
        first.close.assert_called_once()
        second.close.assert_called_once()
        self.send({})
        third.connect.assert_called_once()

    def test_before_send_failures_are_bounded(self):
        for error, attempts in (
            (TimeoutError(), 3),
            (ssl.SSLCertVerificationError(), 1),
            (socket.gaierror(socket.EAI_NONAME, "permanent"), 1),
            (ssl.SSLError("unexpected"), 1),
        ):
            c = connection()
            c.connect.side_effect = error
            self.factory.return_value = c
            event = {}
            with self.assertRaises(type(error)):
                self.send(event)
            self.assertFalse(event["sent"])
            self.assertEqual(len(event["setup"]), attempts)
            self.assertEqual(c.connect.call_count, attempts)
            c.request.assert_not_called()

    def test_wall_clock_bound_includes_reused_connections(self):
        c = connection()
        self.factory.return_value = c
        self.send({})
        event = {}
        with self.assertRaises(TimeoutError):
            self.client.post(b"request", b"fixture", time.monotonic() - 1, event)
        self.assertFalse(event["sent"])
        c.request.assert_called_once()
        c.close.assert_called_once()

    def test_uncertain_submissions_and_authentication_never_replay(self):
        for stage, error in (
            ("send", BrokenPipeError()),
            ("headers", RemoteDisconnected()),
            ("body", IncompleteRead(b"incomplete")),
            ("body", ssl.SSLEOFError()),
        ):
            c = connection()
            self.factory.return_value = c
            method = {"send": c.request, "headers": c.getresponse, "body": c.getresponse.return_value.read}
            method[stage].side_effect = error
            e = {}
            with self.assertRaises(type(error)):
                self.send(e)
            self.assertEqual((e["sent"], e["stage"]), (True, stage))
            c.request.assert_called_once()
            c.close.assert_called_once()
        for status in (302, 401, 403, 429, 503):
            c = connection(status)
            self.factory.return_value = c
            with self.assertRaisesRegex(HTTPException, str(status)):
                self.send({})
            c.request.assert_called_once()
            c.close.assert_called_once()
        self.pause.assert_not_called()
