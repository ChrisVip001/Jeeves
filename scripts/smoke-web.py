#!/usr/bin/env python3
"""Offline Web smoke through authenticated HTTP and the real Rust runtime."""
from contextlib import contextmanager
import importlib.util
import json
import os
import re
import signal
import socket
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request
import urllib.parse

from fixture_profile import write_profile
from gateway_fixture import RUNTIME_TOKEN, gateway

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('desktop_smoke', ROOT / 'scripts/smoke-desktop.py')
fixture = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixture)


def start(home, port, extra_env=None):
    provider = fixture.ThreadingHTTPServer(('127.0.0.1', 0), fixture.Provider)
    threading.Thread(target=provider.serve_forever, daemon=True).start()
    binary = Path(os.environ['CARGO_TARGET_DIR']) / 'debug/jeeves' if os.environ.get('CARGO_TARGET_DIR') else ROOT / 'target/debug/jeeves'
    rpc = fixture.Rpc(binary, home)
    try:
        rpc.call('model/save', {'id': 'local-fixture', 'provider': 'ollama', 'model': 'fixture', 'smallModel': 'fixture', 'baseUrl': f'http://127.0.0.1:{provider.server_port}/v1', 'makeActive': True})
        rpc.call('config/write', {'patch': {'consolidateEvery': 1000}})
    finally:
        rpc.close()
    return provider, start_runtime(home, port, extra_env)


def start_runtime(home, port, extra_env=None):
    binary = ROOT / 'target/debug/jeeves' if not os.environ.get('CARGO_TARGET_DIR') else Path(os.environ['CARGO_TARGET_DIR']) / 'debug/jeeves'
    env = {k: v for k, v in os.environ.items() if not k.startswith('JEEVES_')}
    env.update(JEEVES_HOME=str(home), JEEVES_PORT=str(port), JEEVES_PROVIDER='ollama', JEEVES_OPS_TOKEN=RUNTIME_TOKEN)
    env.update(extra_env or {})
    write_profile(home, search_ddg=False, write_enabled=True, approval="on-request")
    with (Path(home) / 'server.log').open('a') as log:
        process = subprocess.Popen([str(binary), 'runtime'], env=env, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
    return process


def request(base, path, body=None, auth=True, timeout=20):
    headers = {'Authorization': 'Bearer ' + RUNTIME_TOKEN} if auth else {}
    if body is not None:
        headers['Content-Type'] = 'application/json'
    req = urllib.request.Request(base + path, data=json.dumps(body).encode() if body is not None else None, headers=headers)
    with urllib.request.urlopen(req, timeout=timeout) as response:
        return json.load(response)


def stream(base, session, message, approve=False):
    req = urllib.request.Request(base + '/api/interaction', data=json.dumps({'sessionId': session, 'message': message, 'messageId': str(time.time_ns())}).encode(), headers={'Authorization': 'Bearer ' + RUNTIME_TOKEN, 'Content-Type': 'application/json'})
    events = []
    with urllib.request.urlopen(req, timeout=20) as response:
        for line in response:
            if not line.startswith(b'data: '):
                continue
            event = json.loads(line[6:])
            events.append(event)
            if approve and event['type'] == 'approvalRequested':
                params = {'turnId': event['turnId'], 'requestId': event['requestId'], 'approved': True, 'remember': 'once'}
                assert request(base, '/api/approval', params)['accepted']
                assert not request(base, '/api/approval', params)['accepted']
    return events


class NotificationDeadline(RuntimeError):
    pass


@contextmanager
def notification_deadline(seconds):
    # An idle socket timeout cannot bound a stream that keeps sending heartbeats.
    def expire(_signal, _frame):
        raise NotificationDeadline("Notification deadline exceeded")

    previous = signal.signal(signal.SIGALRM, expire)
    try:
        signal.setitimer(signal.ITIMER_REAL, seconds)
        yield
    finally:
        signal.setitimer(signal.ITIMER_REAL, 0)
        signal.signal(signal.SIGALRM, previous)


def phase(label):
    print(f"Web smoke: {label}", flush=True)


def matched_events(lines, execution_session):
    turn = None
    for line in lines:
        if not line.startswith(b'data: '):
            continue
        event = json.loads(line[6:])
        if turn is None and event.get('type') == 'turnStarted' and event.get('sessionId') == execution_session:
            turn = event['turnId']
        if turn and event.get('turnId') == turn:
            yield event
            if event['type'] == 'turnCompleted':
                return


def task_stream(base, session, message, approve=False):
    req = urllib.request.Request(base + '/api/notifications',
                                 headers={'Authorization': 'Bearer ' + RUNTIME_TOKEN})
    events = []
    task_id = None
    phase("subscribe to task notifications")
    try:
        with notification_deadline(45), urllib.request.urlopen(req, timeout=20) as response:
            task = request(base, '/api/task', {'action': 'create', 'sessionId': session, 'title': message})['task']
            task_id = task['id']
            started = request(base, '/api/task', {'action': 'start', 'taskId': task_id, 'message': message})['task']
            assert started['id'] == task_id
            execution_session = started['executionSessionId']
            phase(f"await completion for task {task_id}")
            for event in matched_events(response, execution_session):
                events.append(event)
                if approve and event['type'] == 'approvalRequested':
                    phase(f"answer approval for turn {event['turnId']}")
                    params = {'turnId': event['turnId'], 'requestId': event['requestId'], 'approved': True, 'remember': 'once'}
                    assert request(base, '/api/approval', params)['accepted']
                    assert not request(base, '/api/approval', params)['accepted']
                if event['type'] == 'turnCompleted':
                    return events
    except NotificationDeadline as error:
        snapshot = {}
        if task_id:
            try:
                task = next((t for t in request(base, '/api/tasks', timeout=3)['tasks'] if t['id'] == task_id), {})
                snapshot = {key: task.get(key) for key in ('status', 'dispatchState', 'currentTurnId')}
            except (OSError, ValueError, KeyError):
                snapshot = {'status': 'unavailable'}
        raise AssertionError(f"Task {task_id} timed out: {snapshot}; matched events: {[e['type'] for e in events]}") from error
    raise AssertionError(f'Task {task_id} completed without its receipt')


def custom_connector(base, session, home):
    recovery = importlib.util.spec_from_file_location('recovery', ROOT / 'scripts/smoke-recovery.py')
    module = importlib.util.module_from_spec(recovery)
    recovery.loader.exec_module(module)
    server = Path(home) / 'fixture.py'
    server.write_text(module.MCP_PROGRAM)
    spec = dict(name='custom', command=sys.executable, args=[str(server), str(home), 'normal'], createOnly=True)
    def visible():
        return any(c['id'] == 'mcp:custom' for c in request(base, '/api/capability')['cards'])
    assert not visible()
    assert request(base, '/api/mcp/save', spec)['ok']
    assert visible(), 'saved connection missing from a previously cached list'
    row = request(base, '/api/connector/tools?id=mcp:custom')
    assert row == {'tools':[{'name':'commit','effect':'write','disabled':False}], 'editable':True}, row
    switch = dict(id='mcp:custom', tool='commit')
    for disabled in [True, False]:
        current = request(base, '/api/connector/tools/set', dict(switch, disabled=disabled))
        assert current['tools'][0]['disabled'] == disabled
        events = task_stream(base, session, 'custom-connector-fixture', approve=True)
        asks = [e for e in events if e['type'] == 'approvalRequested']
        if disabled:
            assert not asks and not (Path(home) / 'commits').exists()
            assert any(
                e.get('tool') == 'find_tools' and 'No match for "custom_commit"' in e.get('output', '')
                for e in events
            ), events
        else:
            assert len(asks) == 1, {
                'approvalCount': len(asks),
                'approvals': [{key: ask.get(key) for key in ('requestId', 'turnId', 'tool')} for ask in asks],
                'eventTypes': [event['type'] for event in events],
            }
            assert 'synthetic' in asks[0]['argsPreview'], 'Expected the synthetic value in the approval preview'
            assert any(e['type'] == 'toolCompleted' and 'receipt local-1' in e['output'] for e in events)
            assert module.count(Path(home) / 'commits') == 1
    assert request(base, '/api/mcp/remove', {'name':'custom'})['ok']
    assert not visible()


def device_pairing(base):
    # The fixture signs with Node's Ed25519 implementation, independently of the Rust verifier.
    node = """
      const {generateKeyPairSync,sign} = require('node:crypto');
      const {publicKey,privateKey} = generateKeyPairSync('ed25519');
      const deviceId = Buffer.from(publicKey.export({format:'jwk'}).x,'base64url').toString('base64');
      console.log(deviceId);
      require('node:readline').createInterface({input:process.stdin}).on('line', line => {
        console.log(sign(null,Buffer.from(line),privateKey).toString('base64'));
      });
    """
    with subprocess.Popen(['node','-e',node], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as signer:
        try:
            device_id = signer.stdout.readline().strip()
            params = dict(deviceId=device_id, capabilities=['browserControl','approvalReview'], expectedGeneration=0)
            for path, body in [('pair', params), ('revoke', dict(deviceId=device_id, expectedGeneration=1))]:
                try:
                    request(base, '/api/device/' + path, body, auth=False)
                    raise AssertionError('device administration needs the cockpit credential')
                except urllib.error.HTTPError as error:
                    assert error.code == 401
            grant = request(base, '/api/device/pair', params)
            report = dict(deviceId=device_id, grantId=grant['grantId'], generation=grant['generation'],
                          capability='browserControl', sequence=1)
            payload = ['jeeves.device.report.v1', device_id, grant['grantId'], grant['generation'], 'browserControl', 1]
            signer.stdin.write(json.dumps(payload, separators=(',', ':')) + '\n')
            signer.stdin.flush()
            report['signature'] = signer.stdout.readline().strip()
            assert request(base, '/api/device/report', report, auth=False) == {'sequence':1}
            assert request(base, '/api/device')['devices'][0]['lastSequence'] == 1
            locator = dict(deviceId=device_id, grantId=grant['grantId'], generation=1, taskId='fixture', turnId='turn', approvalRequestId='ask', approvalVersion=1)
            read = ['jeeves.approval.notice.v1', device_id, grant['grantId'], 1, 'fixture', 'turn', 'ask', 1, None]
            signer.stdin.write(json.dumps(read, separators=(',', ':')) + '\n')
            signer.stdin.flush()
            locator['signature'] = signer.stdout.readline().strip()
            path = '/api/approval/notice?' + urllib.parse.urlencode(locator)
            for endpoint, body in [(path, None), ('/api/approval/notice', dict(locator, approved=True)), ('/api/approval/push-key', {})]:
                try:
                    request(base, endpoint, body, auth=False)
                    raise AssertionError('approval notice route requires cockpit authentication')
                except urllib.error.HTTPError as error:
                    assert error.code == 401
            assert request(base, '/api/approval/push-key', {}) == {'publicKey': None}
            assert request(base, path) == {'status': 'expired', 'approval': None}
            assert request(base, '/api/device/revoke', dict(deviceId=device_id, expectedGeneration=1))['revoked']
            assert request(base, path) == {'status': 'revoked', 'approval': None}
            try:
                request(base, '/api/device/report', report, auth=False)
                raise AssertionError('revoked report accepted')
            except urllib.error.HTTPError as error:
                assert error.code == 400
        finally:
            signer.stdin.close()


def seed_mail_followups(base, home):
    import sqlite3
    session = request(base, '/api/session/main')['sessionId']
    tasks = []
    for label in ('travel', 'review'):
        task = request(base, '/api/task', {'action':'create', 'sessionId':session,
                       'title':f'Mail fixture {label}', 'maxRounds':1})['task']
        tasks.append(task['id'])
        with sqlite3.connect(Path(home) / 'state.db') as db:
            db.execute("INSERT INTO task_dispatch(task_id,session_id,turn_id,message,state) VALUES(?,?,?,?, 'finished')",
                       (task['id'], f'task-work:{label}', f'fixture:{label}', task['title']))
            db.execute("INSERT INTO external_actions(id,task_id,account,envelope,state) VALUES(?,?,?,?,'queued')",
                       (f'mail-{label}', task['id'], 'fixture', json.dumps({'subject': label, 'body': f'{label} fixture body'})))
    return tasks


def protocol_smoke(base, home):
    import sqlite3
    session = request(base, '/api/session/main')['sessionId']
    def create(title):
        return request(base, '/api/task', {'action': 'create', 'sessionId': session, 'title': title})['task']['id']
    known, corrupt = create("Stored run history"), create("Unknown stored status")
    with sqlite3.connect(Path(home) / 'state.db') as db:
        task_session = 'task-work:row-id-boundary'
        db.execute("INSERT INTO task_dispatch(task_id,session_id,turn_id,message,state) VALUES(?,?,?,'boundary','finished')",
                   (known, task_session, 'row-id-boundary'))
        db.executemany("INSERT INTO chat_log(id,session_id,role,content) VALUES(?,?,?,?)",
                       [(2**53, task_session, 'user', 'Boundary request'),
                        (2**53 + 1, task_session, 'assistant', 'Boundary reply')])
        db.execute("INSERT INTO task_completions(task_id,session_id,title,is_goal,status,reason,notify_requested) VALUES(?,?,'Boundary receipt',0,'done','fixture',0)",
                   (known, session))
        for status in ('running', 'waiting', 'suspended', 'completed', 'failed', 'cancelled', 'unknown'):
            db.execute("INSERT INTO task_runs(id, task_id, status) VALUES(?,?,?)",
                       ('fixture-' + status, corrupt if status == 'unknown' else known, status))
    with gateway(base, home) as (_, workspace, cookie):
        subprocess.run(['node', str(ROOT / 'scripts/smoke-web-protocol.mjs'), workspace, known, corrupt],
                       input=cookie, text=True, check=True, timeout=90)


def run(port=0, hold=False, mail_followup=False, protocol=False):
    if not port:
        with socket.socket() as reservation:
            reservation.bind(('127.0.0.1', 0))
            port = reservation.getsockname()[1]
    with tempfile.TemporaryDirectory(prefix='jeeves-web-smoke-') as home:
        phase("start disposable runtime")
        provider, process = start(home, port)
        base = f'http://127.0.0.1:{port}'
        try:
            for _ in range(100):
                if process.poll() is not None:
                    raise AssertionError('Runtime exited before becoming ready: ' + (Path(home) / 'server.log').read_text()[-2000:])
                startup = (Path(home) / 'server.log').read_text(encoding='utf-8')
                ready = re.search(r'Jeeves Runtime → (http://[^\s]+)', startup)
                if ready:
                    base = ready[1]
                try:
                    if not ready:
                        time.sleep(.1)
                        continue
                    request(base, '/api/model/catalog')
                    break
                except (OSError, urllib.error.URLError):
                    time.sleep(.1)
            else:
                raise AssertionError('Runtime startup timed out')
            if protocol:
                protocol_smoke(base, home)
                return
            try:
                request(base, '/api/session/permission?sessionId=missing', auth=False)
                raise AssertionError('permission API must require authentication')
            except urllib.error.HTTPError as error:
                assert error.code == 401
            try:
                request(base, '/api/connector/catalog', auth=False)
                raise AssertionError('catalog requires cockpit authentication')
            except urllib.error.HTTPError as error:
                assert error.code == 401
            for route, body in [('input', {}), ('download', {}), ('downloads?taskId=test', None)]:
                try:
                    request(base, '/api/browser/' + route, body, auth=False)
                    raise AssertionError('remote browser operations require cockpit authentication')
                except urllib.error.HTTPError as error:
                    assert error.code == 401
            for route, body in [('control', None), ('stop', {}), ('release', {'expectedGeneration': 1})]:
                try:
                    request(base, '/api/executor/' + route, body, auth=False)
                    raise AssertionError('executor controls require cockpit authentication')
                except urllib.error.HTTPError as error:
                    assert error.code == 401
            assert not request(base, '/api/executor/control')['stopped']
            stop = request(base, '/api/executor/stop', {})
            assert stop['stopped'] and stop == request(base, '/api/executor/stop', {})
            assert not request(base, '/api/executor/release', {'expectedGeneration':stop['generation']})['stopped']
            phase("check device pairing")
            device_pairing(base)
            catalog = request(base, '/api/connector/catalog')['entries']
            assert len(catalog) == 20
            mail = next(row for row in catalog if row['id'] == 'email')
            assert mail['manifest']['verbs']['mail.send'] == 'email_send'
            manifest = {'category': 'tasks', 'tools': {'list': {'effect': 'read', 'resource': 'fixture'}},
                        'verbs': {'tasks.list': 'list'}}
            server = dict(name='fixture-tasks', url='http://127.0.0.1:1', manifest=manifest)
            assert request(base, '/api/mcp/save', server)['ok']
            saved = (Path(home) / 'mcp.json').read_bytes()
            duplicate = dict(server, createOnly=True, command='unused')
            duplicate.pop('url')
            assert 'already exists' in str(request(base, '/api/mcp/save', duplicate))
            assert (Path(home) / 'mcp.json').read_bytes() == saved
            for bad_server in [
                dict(name='bad', url='https://fixture.invalid/path?access_token=fixture'),
                dict(name='bad', url='http://fixture.invalid', auth_env='FIXTURE_KEY'),
                dict(name='bad', url='https://fixture.invalid', auth_env='FIXTURE_KEY', oauth=True),
                dict(name='bad', command='unused', oauth=True),
            ]:
                result = request(base, '/api/mcp/save', bad_server)
                assert not result.get('ok', False) and 'access_token=fixture' not in str(result)
                assert (Path(home) / 'mcp.json').read_bytes() == saved
            invalid = dict(manifest, tools={'list': {}, 'unknown': {'effect': 'read'}})
            assert not request(base, '/api/mcp/save', dict(server, manifest=invalid)).get('ok', False)
            assert (Path(home) / 'mcp.json').read_bytes() == saved
            card = request(base, '/api/capability/probe', {'id': 'mcp:fixture-tasks'})['card']
            assert card['manifest']['category'] == 'tasks' and card['manifest']['verbs'] == manifest['verbs']
            assert card['manifest']['tools']['list']['resource'] == 'fixture'
            tools_url = '/api/connector/tools?id=mcp:fixture-tasks'
            before = request(base, tools_url)
            assert before['editable'] and before['tools'] == [{'name':'list', 'effect':'read', 'disabled':False}], before
            switch = {'id':'mcp:fixture-tasks', 'tool':'list', 'disabled':True}
            assert request(base, '/api/connector/tools/set', switch)['tools'][0]['disabled']
            assert request(base, tools_url)['tools'][0]['disabled']
            assert not request(base, '/api/connector/tools/set', dict(switch, disabled=False))['tools'][0]['disabled']
            assert request(base, '/api/mcp/remove', {'name': 'fixture-tasks'})['ok']
            duties = '/api/responsibilities'
            contract = {'id': 'fixture-duty', 'purpose': 'Summarize fixture notes', 'sources': ['fixture:notes'],
                        'cron': '0 9 * * 1', 'expiresAt': '2099-01-01T00:00:00Z', 'budget': {'tools': 2}}
            assert request(base, duties)['responsibilities'] == []
            review_url = duties + '/prepare'
            for _ in range(2):
                reviewed = request(base, review_url, dict(contract, purpose='  Summarize fixture notes '))
                assert reviewed['purpose'] == contract['purpose'] and reviewed['id'] == contract['id']
            assert request(base, duties)['responsibilities'] == []
            for bad_contract, authenticated, status in [
                (contract, False, 401),
                (dict(contract, budget={'tokens': 12, 'tools': 0}), True, 400),
                (dict(contract, budget={'tokens': 12, 'toolz': 1}), True, 400),
            ]:
                for url in (review_url, duties):
                    try:
                        request(base, url, bad_contract, auth=authenticated)
                        raise AssertionError('invalid or unauthorized responsibility accepted')
                    except urllib.error.HTTPError as error:
                        assert error.code == status
            assert request(base, duties)['responsibilities'] == []
            registered = request(base, duties, reviewed)
            assert registered['status'] == 'active' and registered['contract'] == reviewed
            for paused, expected in [(True, 'paused'), (False, 'active')]:
                assert request(base, duties + '/pause', {'id': contract['id'], 'paused': paused})['status'] == expected
            assert request(base, duties)['responsibilities'][0]['contract']['budget'] == {'tools': 2}
            session = request(base, '/api/session/main')['sessionId']
            policy = request(base, '/api/session/permission?sessionId=' + session)
            assert policy['mode'] == 'standard'
            phase("check custom connector")
            custom_connector(base, session, home)
            params = {'sessionId': session, 'mode': 'fullAccess', 'expectedRevision': 1, 'confirmFullAccess': False}
            try:
                request(base, '/api/session/permission', params)
                raise AssertionError('full access must require confirmation')
            except urllib.error.HTTPError as error:
                assert error.code == 400
            config = request(base, '/api/config')['config']
            assert config['provider'] == 'ollama'
            request(base, '/api/config', {'patch': {'maxTokens': 4096}})
            try:
                request(base, '/api/config', {'patch': {'maxTokens': -1, 'historyTurns': 40}})
                raise AssertionError('invalid config must reject the whole patch')
            except urllib.error.HTTPError as error:
                assert error.code == 400
            assert request(base, '/api/config')['config']['historyTurns'] == config['historyTurns']
            phase("check ordinary interaction")
            with notification_deadline(45):
                events = stream(base, session, 'hello fixture')
            assert any(e['type'] == 'textDelta' for e in events)
            assert any(e['type'] == 'turnCompleted' for e in events)
            events = task_stream(base, session, 'approval-fixture', approve=True)
            assert sum(e['type'] == 'approvalRequested' for e in events) == 1
            assert any(e['type'] == 'toolCompleted' and e['status'] == 'ok' for e in events)
            request(base, '/api/session/permission', {'sessionId': session, 'mode': 'readOnly', 'expectedRevision': 1, 'confirmFullAccess': False})
            events = task_stream(base, session, 'approval-fixture')
            assert not any(e['type'] == 'approvalRequested' for e in events)
            assert any(e['type'] == 'toolCompleted' and 'Read-only' in e['output'] for e in events)
            assert len(request(base, '/api/session?sessionId=' + session)['data']) >= 6
            if mail_followup:
                mail_tasks = seed_mail_followups(base, home)
                print('Mail fixture tasks ' + json.dumps(mail_tasks), flush=True)
            phase("check gateway assets")
            with gateway(base, home) as (origin, workspace, cookie):
                def asset(url):
                    request = urllib.request.Request(url, headers={'Cookie': cookie})
                    with urllib.request.urlopen(request, timeout=10) as response:
                        return response.read()
                assert b'composer-context' in asset(workspace)
                assert b'--jeeves-background' in asset(workspace + 'style.css')
                print('Web smoke passed' + ('; ' + json.dumps(dict(origin=origin, workspace=workspace, cookie=cookie)) if hold else ''), flush=True)
                if hold:
                    action = input()
                    if action == "verify" and mail_followup:
                        import sqlite3
                        with sqlite3.connect(Path(home) / 'state.db') as db:
                            assert db.execute("SELECT id,state FROM external_actions WHERE account='fixture' ORDER BY id").fetchall() == [
                                ('mail-review', 'queued'), ('mail-travel', 'draft')]

        finally:
            phase("stop disposable runtime")
            process.terminate()
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=5)
            provider.shutdown()
            provider.server_close()


if __name__ == '__main__':
    import argparse
    parser = argparse.ArgumentParser()
    parser.add_argument('--port', type=int, default=0)
    parser.add_argument('--hold', action='store_true')
    parser.add_argument('--mail-followup', action='store_true')
    parser.add_argument('--protocol', action='store_true')
    args = parser.parse_args()
    run(args.port, args.hold, args.mail_followup, args.protocol)
