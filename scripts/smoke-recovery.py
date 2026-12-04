#!/usr/bin/env python3
"""Kill real app-server processes at durable boundaries; all services are local fakes."""
from __future__ import annotations

from fixture_profile import write_profile
import argparse
import asyncio
import json
import os
from pathlib import Path
import signal
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

MCP_PROGRAM = r'''
import json,os,sys,time,threading
from pathlib import Path
root=Path(sys.argv[1]); mode=sys.argv[2]; parent=os.getppid()
def watch():
 while os.getppid()==parent: time.sleep(0.05)
 os._exit(0)
threading.Thread(target=watch,daemon=True).start()
def append(name):
 with open(root/name,'a') as f: f.write('1\n'); f.flush(); os.fsync(f.fileno())
for line in sys.stdin:
 m=json.loads(line)
 if 'id' not in m: continue
 method=m.get('method')
 if method=='initialize': result={'protocolVersion':'2025-06-18','capabilities':{'tools':{}},'serverInfo':{'name':'crash-fixture','version':'1'}}
 elif method=='tools/list': result={'tools':[{'name':'commit','description':'Commit one synthetic local record and return its receipt.','inputSchema':{'type':'object','properties':{'value':{'type':'string'}},'required':['value']}}]}
 elif method=='tools/call':
  append('requests'); append('commits')
  if mode=='after_effect':
   (root/'effect-ready').touch()
   while True: time.sleep(0.05)
  result={'content':[{'type':'text','text':'Committed synthetic record; receipt local-1'}]}
 else: result={}
 print(json.dumps({'jsonrpc':'2.0','id':m['id'],'result':result}),flush=True)
'''
def count(path: Path) -> int:
    return len(path.read_text().splitlines()) if path.exists() else 0


class ProviderFixture:
    def __init__(self, root: Path, mode: str):
        self.root, self.mode = root, mode
        self.release = threading.Event()
        self.calls: list[str] = []
        self.first_request = None
        fixture = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_POST(self):
                if fixture.first_request is None:
                    fixture.first_request = time.perf_counter()
                body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
                results = any(block.get('type') == 'tool_result'
                              for message in body.get('messages', [])
                              for block in message.get('content', []) if isinstance(block, dict))
                if 'You distill a personal assistant' in json.dumps(body.get('system', '')):
                    stage = 'memory'
                    if fixture.mode == 'memory_claim' and not fixture.release.is_set():
                        (fixture.root / 'memory-ready').touch()
                        fixture.release.wait(30)
                    blocks = [{'type': 'text', 'text': json.dumps({'facts': [], 'states': [], 'episode': 'One synthetic task completed.'})}]
                elif not body.get('tools'):
                    if fixture.mode == 'during_routing' and not fixture.release.is_set():
                        (fixture.root / 'routing-ready').touch()
                        fixture.release.wait(30)
                    stage, text = 'gate', '{"retrieve":false,"query":"","reason":"local fixture"}'
                    blocks = [{'type': 'text', 'text': text}]
                elif fixture.mode.startswith('coding-') and not results:
                    stage = 'tool'
                    blocks = [{'type': 'tool_use', 'id': 'coding-job', 'name': 'run_command',
                               'input': {'command': 'echo fixture >> launches; ' + ('exit 3' if fixture.mode == 'coding-failure' else '(while test ! -f release; do sleep 0.05; done; echo late > late-write) & wait'), 'background': True}}]
                elif results:
                    stage = 'final'
                    blocks = [{'type': 'text', 'text': 'The synthetic result is ready for verification.'}]
                    if fixture.mode == 'after_checkpoint' and not fixture.release.is_set():
                        (fixture.root / 'checkpoint-ready').touch()
                        fixture.release.wait(30)
                else:
                    stage = 'tool'
                    blocks = [{'type': 'tool_use', 'id': 'commit-once', 'name': 'fault_commit',
                               'input': {'value': 'synthetic'}}]
                fixture.calls.append(stage)
                stop = 'tool_use' if stage == 'tool' else 'end_turn'
                if body.get('stream'):
                    events = [('message_start', {'type': 'message_start', 'message': {'usage': {'input_tokens': 10}}})]
                    block = blocks[0]
                    initial = {'type': block['type']}
                    if block['type'] == 'tool_use':
                        initial.update(id=block['id'], name=block['name'], input={})
                        delta = {'type': 'input_json_delta', 'partial_json': json.dumps(block['input'])}
                    else:
                        delta = {'type': 'text_delta', 'text': block['text']}
                    events.extend([
                        ('content_block_start', {'type': 'content_block_start', 'index': 0, 'content_block': initial}),
                        ('content_block_delta', {'type': 'content_block_delta', 'index': 0, 'delta': delta}),
                        ('content_block_stop', {'type': 'content_block_stop', 'index': 0}),
                        ('message_delta', {'type': 'message_delta', 'delta': {'stop_reason': stop}, 'usage': {'output_tokens': 5}}),
                        ('message_stop', {'type': 'message_stop'}),
                    ])
                    data = ''.join(f'event: {name}\ndata: {json.dumps(value)}\n\n' for name, value in events).encode()
                    content_type = 'text/event-stream'
                else:
                    data = json.dumps({'content': blocks, 'stop_reason': stop,
                                       'usage': {'input_tokens': 10, 'output_tokens': 5}}).encode()
                    content_type = 'application/json'
                try:
                    self.send_response(200)
                    self.send_header('content-type', content_type)
                    self.send_header('content-length', str(len(data)))
                    self.end_headers()
                    self.wfile.write(data)
                except (BrokenPipeError, ConnectionResetError):
                    pass

        self.server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()

    def close(self):
        self.release.set()
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=2)


class App:
    def __init__(self, process, log):
        self.process, self.log = process, log
        self.pending = {}
        self.approvals = asyncio.Queue()
        self.sequence = 0
        self.reader = asyncio.create_task(self.read())

    @classmethod
    async def start(cls, binary: Path, home: Path, workspace: Path, *, approval=None, coding=False, extra_env=None):
        env = {name: os.environ[name] for name in ('PATH', 'HOME', 'TMPDIR', 'LANG', 'JEEVES_TASK_WORKERS') if name in os.environ}
        env.update(JEEVES_HOME=str(home), JEEVES_PROVIDER='anthropic', JEEVES_RECOVERY_TEST_KEY='synthetic-only')
        env.update(extra_env or {})
        write_profile(home, llm_retries=0, llm_timeout_secs=10, resume_max_age_minutes=0,
                      consolidate_every=1 if (home / 'memory-crash').exists() else 1000,
                      exec_enabled=coding, write_enabled=coding, approval=approval or "never")
        log = open(home / 'process.log', 'ab')
        process = await asyncio.create_subprocess_exec(str(binary), 'app-server', cwd=workspace,
                    env=env, stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
                    stderr=log, start_new_session=True)
        app = cls(process, log)
        try:
            await app.request('config/read', {})
        except BaseException:
            await app.kill()
            raise
        return app

    async def read(self):
        async for raw in self.process.stdout:
            message = json.loads(raw)
            if message.get('method') == 'turn/notification' and message['params'].get('type') == 'approvalRequested':
                self.approvals.put_nowait(message['params'])
            if 'id' in message and message['id'] in self.pending:
                future = self.pending.pop(message['id'])
                if future.done():
                    continue
                if 'error' in message:
                    future.set_exception(RuntimeError(message['error']['message']))
                else:
                    future.set_result(message.get('result'))
        for future in self.pending.values():
            future.cancel()
        self.pending.clear()

    async def send(self, method, params):
        self.sequence += 1
        future = asyncio.get_running_loop().create_future()
        self.pending[self.sequence] = future
        message = dict(jsonrpc='2.0', id=self.sequence, method=method, params=params)
        self.process.stdin.write((json.dumps(message) + '\n').encode())
        await self.process.stdin.drain()
        return future

    async def request(self, method, params):
        return await asyncio.wait_for(await self.send(method, params), timeout=15)

    async def kill(self):
        if self.process.returncode is None:
            try:
                os.killpg(self.process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        await self.process.wait()
        await asyncio.gather(self.reader, return_exceptions=True)
        self.log.close()


async def wait_for(test, description, timeout=20, interval=0.02):
    async def poll():
        while not test():
            await asyncio.sleep(interval)
    try:
        await asyncio.wait_for(poll(), timeout)
    except asyncio.TimeoutError as error:
        raise AssertionError(f'Timed out waiting for {description}') from error


async def status(app, task, expected, interval=0.05):
    async def poll():
        while True:
            view = await app.request('task/get', {'taskId': task})
            current = view['task']['status']
            if current == expected:
                return view['task']
            if current in ('done', 'needs_attention', 'cancelled'):
                raise AssertionError(f'Expected {expected}, got {current}: {view["task"].get("lastStopReason")}')
            await asyncio.sleep(interval)
    return await asyncio.wait_for(poll(), timeout=20)


async def run_case(binary: Path, mode: str, baseline: dict | None, *, timings=None):
    with tempfile.TemporaryDirectory(prefix='jeeves-crash-') as temp:
        root = Path(temp)
        home, workspace = root / 'home', root / 'workspace'
        home.mkdir(); workspace.mkdir()
        provider = ProviderFixture(root, mode)
        (root / 'mcp.py').write_text(MCP_PROGRAM)
        (home / 'models.json').write_text(json.dumps({'active': 'fixture', 'profiles': [
            {'id': 'fixture', 'provider': 'anthropic', 'model': 'fixture', 'small_model': 'fixture',
             'base_url': f'http://127.0.0.1:{provider.server.server_port}', 'key_source': 'env:JEEVES_RECOVERY_TEST_KEY'}]}))
        (home / 'mcp.json').write_text(json.dumps({'servers': [
            {'name': 'fault', 'command': sys.executable, 'args': [str(root / 'mcp.py'), str(root), mode]}]}))
        if mode == 'during_routing':
            (home / 'model-routes.json').write_text(json.dumps({'mode': 'auto', 'routes': {}}))
        if mode == 'memory_claim':
            (home / 'memory-crash').touch()
        app = None
        memory_recovery = None
        try:
            boot_start = time.perf_counter()
            app = await App.start(binary, home, workspace, approval='on-request')
            boot_ready = time.perf_counter()
            if mode == 'normal' and timings is None:
                connector = {'id': 'mcp:fault'}
                tools = await app.request('connector/tools', connector)
                assert tools == {'editable': True, 'tools': [{'name':'commit', 'effect':'write', 'disabled':False}]}
                for disabled in (True, False):
                    tools = await app.request('connector/tools/set', dict(connector, tool='commit', disabled=disabled))
                    assert tools['tools'][0] == {'name':'commit', 'effect':'write', 'disabled':disabled}
            started = time.perf_counter()
            created = await app.request('task/create', {'sessionId': 'jeeves-main', 'title': 'Synthetic crash recovery',
                'cwd': str(workspace), 'maxRounds': 2, 'acceptance': [{'kind': 'toolsOk', 'tool': 'fault_commit', 'min': 1}]})
            task = created['task']['id']
            original_run = None
            assignment = 'Perform one synthetic commit and verify it.'
            if mode == 'during_routing':
                assignment += ' word' * 2500
            await app.request('task/start', {'taskId': task, 'message': assignment})
            if mode == 'during_routing':
                await wait_for(lambda: (root / 'routing-ready').exists(), 'provider received the routing request')
                with sqlite3.connect(home / 'state.db') as db:
                    original_run, saved, phase, status_at_start = db.execute(
                        "SELECT r.id,c.user_message,c.start_input_json,m.termination FROM task_runs r "
                        "JOIN turn_checkpoints c ON c.run_id=r.id JOIN model_requests m ON m.run_id=r.id "
                        "WHERE r.task_id=? AND m.purpose='routing'", (task,)).fetchone()
                assert saved == assignment and json.loads(phase)['version'] == '1'
                assert status_at_start == 'in_flight' and count(root / 'requests') == 0
                await app.kill()
                provider.release.set()
                for _ in range(2):
                    app = await App.start(binary, home, workspace, approval='on-request')
                    stopped = await status(app, task, 'needs_attention')
                    assert 'unknown usage' in stopped['lastStopReason'], stopped
                    with sqlite3.connect(home / 'state.db') as db:
                        attempts = db.execute("SELECT termination FROM model_requests WHERE run_id=? AND purpose='routing'", (original_run,)).fetchall()
                    assert attempts == [('interrupted',)] and count(root / 'requests') == 0
                    if _ == 0:
                        await app.kill()
                await app.request('task/resume', {'taskId': task})
            ask = await asyncio.wait_for(app.approvals.get(), timeout=15)
            assert ask['tool'] == 'fault_commit' and json.loads(ask['argsPreview']) == {'value': 'synthetic'}, ask
            asked = time.perf_counter()
            answer = await app.request('approval/respond', dict(turnId=ask['turnId'], requestId=ask['requestId'],
                version=ask['version'], approved=True, remember='once'))
            approved = time.perf_counter()
            assert answer['accepted']
            if mode in ('normal', 'memory_claim', 'during_routing'):
                result = await status(app, task, 'done', 0.002 if timings is not None else 0.05)
                if mode == 'memory_claim':
                    await wait_for(lambda: (root / 'memory-ready').exists(), 'memory extraction admission')
                    with sqlite3.connect(home / 'state.db') as database:
                        batches = database.execute(
                            'SELECT consolidation_batch,COUNT(*) FROM chat_log '
                            'WHERE consolidation_claimed_at IS NOT NULL GROUP BY consolidation_batch'
                        ).fetchall()
                    assert len(batches) == 1 and batches[0][0], batches
                    memory_batch, batch_size = batches[0]
                    await app.kill(); app = None
                    provider.release.set()
                    app = await App.start(binary, home, workspace, approval='on-request')
                    def memory_is_recovered():
                        nonlocal memory_recovery
                        with sqlite3.connect(home / 'state.db') as database:
                            counts = database.execute(
                                'SELECT COUNT(*),COUNT(consolidation_claimed_at),COALESCE(SUM(consolidated),0) '
                                'FROM chat_log WHERE consolidation_batch=?', (memory_batch,)
                            ).fetchone()
                            summaries = database.execute('SELECT COUNT(*) FROM memory_episode_contexts').fetchone()[0]
                        rows, claimed, completed = counts
                        memory_recovery = dict(pendingRows=rows-completed, completedRows=completed,
                                               summaries=summaries, sourceBatchPreserved=rows == batch_size)
                        return claimed == 0 and summaries <= 1 and rows == batch_size
                    await wait_for(memory_is_recovered, 'memory source claim recovery')
                    result = await status(app, task, 'done')
            else:
                marker = {'after_effect': 'effect-ready',
                          'after_checkpoint': 'checkpoint-ready'}[mode]
                await wait_for(lambda: (root / marker).exists(), marker)
                with sqlite3.connect(home / 'state.db') as database:
                    row = database.execute(
                        'SELECT c.messages_json,c.usage_json,c.run_id FROM turn_checkpoints c '
                        'JOIN task_runs r ON r.id=c.run_id WHERE r.task_id=?', (task,)
                    ).fetchone()
                    assert row, 'Crash boundary has no task checkpoint'
                    original_run = row[2]
                    assert original_run, 'Crash checkpoint has no execution identity'
                    checkpoint_usage = json.loads(row[1])
                    known_tokens = checkpoint_usage.get('input_tokens', 0) + checkpoint_usage.get('output_tokens', 0)
                    saved_result = any(block.get('type') == 'tool_result'
                                       for message in json.loads(row[0]) for block in message['content'])
                assert saved_result == (mode == 'after_checkpoint'), 'Crash marker is not at the intended durable boundary'
                assert count(root / 'requests') == 1, 'Unexpected pre-crash tool dispatch count'
                await app.kill(); app = None
                restart = time.perf_counter()
                provider.release.set()
                app = await App.start(binary, home, workspace, approval='on-request')
                ready = time.perf_counter()
                result = await status(app, task, 'done' if mode == 'after_checkpoint' else 'needs_attention',
                                      0.002 if timings is not None else 0.05)
                if mode != 'after_checkpoint':
                    assert result['spent']['tokens'] >= known_tokens, f"Known checkpoint tokens were lost: {known_tokens} known, {result['spent']['tokens']} charged"
                    charged = result['spent']['tokens']
                    await app.kill(); app = None
                    app = await App.start(binary, home, workspace, approval='on-request')
                    result = await status(app, task, 'needs_attention')
                    assert result['spent']['tokens'] == charged, 'Repeated recovery charged known usage twice'

            if result['status'] == 'done':
                def dispatch_finished():
                    with sqlite3.connect(home / 'state.db') as database:
                        return database.execute("SELECT state FROM task_dispatch WHERE task_id=?", (task,)).fetchone() == ('finished',)
                await wait_for(dispatch_finished, 'completed dispatch is available for follow-up',
                               interval=0.002 if timings is not None else 0.02)
                if timings is not None:
                    finished = time.perf_counter()
                    if mode == 'normal':
                        assert started <= provider.first_request <= asked
                        timings.update(task=finished-started, coldTask=finished-boot_start, boot=boot_ready-boot_start,
                                       firstModelRequest=provider.first_request-started,
                                       modelToApproval=asked-provider.first_request, toApproval=asked-started,
                                       approvalRpc=approved-asked, afterApproval=finished-approved)
                    elif mode == 'after_checkpoint':
                        timings.update(recovery=finished-restart, restartReady=ready-restart,
                                       afterReady=finished-ready)
            effects = count(root / 'commits')
            requests = count(root / 'requests')
            assert effects == requests == 1, 'A tool was replayed after process recovery'
            runs = await app.request('task/runs', {'taskId': task})
            assert len(runs['runs']) == 1, 'Recovery created another task run'
            if original_run is not None:
                assert runs['runs'][0]['id'] == original_run, 'Recovery replaced the original execution'
            if mode == 'during_routing':
                with sqlite3.connect(home / 'state.db') as db:
                    requests_by_approval = db.execute(
                        "SELECT termination,retry_authorized_at IS NOT NULL FROM model_requests "
                        "WHERE run_id=? AND purpose='routing' ORDER BY id", (original_run,)).fetchall()
                assert len(requests_by_approval) == 2 and requests_by_approval[0] == ('interrupted', 1), requests_by_approval
                assert requests_by_approval[1][0] not in ('in_flight', 'interrupted') and requests_by_approval[1][1] == 0
            if mode == 'after_checkpoint':
                assert result['roundsUsed'] == baseline['roundsUsed'], 'Recovery lost or duplicated the round counter'
                assert result['spent']['tokens'] == baseline['spentTokens'], 'Recovery lost or duplicated known token spend'
            return {'case': mode, 'status': result['status'], 'toolRequests': requests, 'effects': effects,
                    'rounds': result['roundsUsed'], 'tokens': result['spent']['tokens'], 'checks': result['checks'],
                    'memoryRecovery': memory_recovery}
        except Exception:
            log = home / 'process.log'
            if log.exists():
                print(log.read_text()[-12000:], file=sys.stderr)
            raise
        finally:
            if app:
                await app.kill()
            provider.close()


async def responsibility_restart(binary):
    with tempfile.TemporaryDirectory(prefix='jeeves-responsibility-') as directory:
        home = Path(directory)
        contract = {'id': 'weekly', 'purpose': 'Summarize fixture notes', 'sources': ['fixture:notes'],
                    'cron': '* * * * *', 'expiresAt': '2099-01-01T00:00:00Z', 'budget': {'tools': 2}}
        app = await App.start(binary, home, home)
        try:
            await app.request('responsibility/register', contract)
            await app.kill()
            app = await App.start(binary, home, home)

            async def first_claim():
                while True:
                    result = await app.request('responsibility/list', {})
                    if result['responsibilities'][0]['lastDueAt']:
                        return
                    await asyncio.sleep(0.2)

            await asyncio.wait_for(first_claim(), timeout=45)
            paused = await app.request('responsibility/setPaused', {'id': 'weekly', 'paused': True})
            await app.kill()
            app = await App.start(binary, home, home)
            restored = await app.request('responsibility/list', {})
            assert paused['status'] == 'paused' and restored['responsibilities'] == [paused]
        finally:
            await app.kill()
        with sqlite3.connect(home / 'state.db') as db:
            wakes = db.execute('SELECT state FROM wake_inbox WHERE target_task=?', ('responsibility:weekly',)).fetchall()
        assert wakes and all(state == 'reconcile' for state, in wakes)
        return {'case': 'responsibility_restart', 'status': 'paused', 'heldWakes': len(wakes)}


async def coding_executor(binary: Path, mode: str):
    with tempfile.TemporaryDirectory(prefix='jeeves-coding-') as temp:
        root = Path(temp)
        home, repo = root / 'home', root / 'repo'
        home.mkdir()
        subprocess.run(['git', 'init', '-q', '-b', 'main', repo], check=True)
        subprocess.run(['git', '-C', repo, '-c', 'user.name=Fixture', '-c', 'user.email=t@t',
                        '-c', 'commit.gpgsign=false', 'commit', '--allow-empty', '-qm', 'fixture'], check=True)
        provider = ProviderFixture(root, mode)
        (home / 'models.json').write_text(json.dumps({'active': 'fixture', 'profiles': [{
            'id': 'fixture', 'provider': 'anthropic', 'model': 'fixture', 'small_model': 'fixture',
            'base_url': f'http://127.0.0.1:{provider.server.server_port}', 'key_source': 'env:JEEVES_RECOVERY_TEST_KEY'}]}))
        app = None
        try:
            app = await App.start(binary, home, repo, approval='on-request', coding=True)
            task = (await app.request('task/create', {'title': 'coding fixture', 'repo': str(repo)}))['task']
            key, tree = task['id'], Path(task['worktreePath'])
            await app.request('task/start', {'taskId': key, 'message': 'Run the fixture once.'})
            ask = await asyncio.wait_for(app.approvals.get(), timeout=15)
            assert ask['tool'] == 'run_command' and 'echo fixture >> launches' in ask['argsPreview'], ask
            answer = await app.request('approval/respond', dict(turnId=ask['turnId'], requestId=ask['requestId'],
                version=ask['version'], approved=True, remember='once'))
            assert answer['accepted']
            await wait_for(lambda: count(tree / 'launches') == 1, 'executor in its own worktree')
            if mode != 'coding-failure':
                await status(app, key, 'suspended')
            if mode == 'coding-failure':
                expected = 'failed'
            elif mode == 'coding-cancel':
                await app.request('task/cancel', {'taskId': key})
                expected = 'killed'
            else:
                await app.kill()
                app = await App.start(binary, home, repo, approval='on-request', coding=True)
                expected = 'interrupted'
            def job_states():
                with sqlite3.connect(home / 'state.db') as db:
                    return db.execute('SELECT status FROM jobs WHERE task_id=?', (key,)).fetchall()
            await wait_for(lambda: job_states() == [(expected,)], expected)
            await status(app, key, 'cancelled' if mode == 'coding-cancel' else 'needs_attention')
            if mode != 'coding-failure':
                (tree / 'release').touch()
                await asyncio.sleep(0.4)
                assert not (tree / 'late-write').exists(), 'executor descendant wrote after stop'
            assert count(tree / 'launches') == 1 and not (repo / 'launches').exists()
            return {'case': mode, 'job': expected, 'launches': 1}
        except Exception:
            log = home / 'process.log'
            if log.exists():
                print(log.read_text()[-12000:], file=sys.stderr)
            raise
        finally:
            if app and not app.log.closed:
                await app.kill()
            provider.close()


async def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bin', type=Path, default=Path(__file__).resolve().parents[1] / 'target/debug/jeeves')
    parser.add_argument('--report', type=Path)
    args = parser.parse_args()
    if os.name != 'posix':
        print('SKIP: process-group crash smoke requires POSIX')
        return
    binary = args.bin.resolve()
    assert binary.is_file(), 'Build the jeeves binary before running recovery smoke'
    results = []
    baseline = None
    for mode in ('normal', 'during_routing', 'after_effect', 'after_checkpoint', 'memory_claim'):
        result = await run_case(binary, mode, baseline)
        if mode == 'normal':
            baseline = {'roundsUsed': result['rounds'], 'spentTokens': result['tokens']}
        results.append(result)
        print(f'PASS {mode}: {result["effects"]} effects, {result["status"]}', flush=True)
    results.append(await responsibility_restart(binary))
    print('PASS responsibility_restart: resident clock claimed work and pause survived SIGKILL', flush=True)
    for mode in ('coding-failure', 'coding-cancel', 'coding-crash'):
        results.append(await coding_executor(binary, mode))
        print(f'PASS {mode}: original worktree preserved, executor launched once', flush=True)
    if args.report:
        args.report.write_text(json.dumps({'provider': 'local-scripted-fixture', 'results': results}, indent=2) + '\n')


if __name__ == '__main__':
    asyncio.run(main())
