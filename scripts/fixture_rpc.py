"""Synchronous client for isolated Jeeves stdio integration tests."""
import json
import os
import queue
import subprocess
import threading
import time


class Rpc:
    def __init__(self, binary, home, extra_env=None, *, base_env=None, cwd=None):
        inherited = os.environ if base_env is None else base_env
        env = {k: v for k, v in inherited.items() if not k.startswith('JEEVES_')}
        env.update(JEEVES_HOME=str(home), JEEVES_PROVIDER='ollama')
        env.update(extra_env or {})
        self.proc = subprocess.Popen([str(binary), 'app-server'], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, env=env, cwd=cwd)
        self.frames = queue.Queue()
        self.next_id = 0
        self.notifications = []
        self.responses = {}
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        for line in self.proc.stdout:
            try:
                self.frames.put(json.loads(line))
            except json.JSONDecodeError:
                self.frames.put({'error': {'message': 'Malformed app-server frame'}})
        self.frames.put({'error': {'message': 'app-server disconnected'}})

    def send(self, method, params):
        self.next_id += 1
        self.proc.stdin.write(json.dumps({'jsonrpc': '2.0', 'id': self.next_id, 'method': method, 'params': params}) + '\n')
        self.proc.stdin.flush()
        return self.next_id

    def until(self, request_id, callback=None):
        start = len(self.notifications)
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            if request_id in self.responses:
                return self.responses.pop(request_id), self.notifications[start:]
            frame = self.frames.get(timeout=max(.1, deadline - time.monotonic()))
            if 'error' in frame:
                raise AssertionError(frame['error'])
            if frame.get('method') == 'turn/notification':
                event = frame['params']
                self.notifications.append(event)
                if callback:
                    callback(event)
            elif 'id' in frame:
                self.responses[frame['id']] = frame['result']
            else:
                raise AssertionError('Unexpected frame')
        raise AssertionError('RPC deadline exceeded')

    def call(self, method, params):
        return self.until(self.send(method, params))[0]

    def close(self):
        self.proc.stdin.close()
        try:
            self.proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait(timeout=5)
        self.proc.stdout.close()
