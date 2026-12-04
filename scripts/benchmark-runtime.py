#!/usr/bin/env python3
"""Compare release binaries through main chat, approved task delivery, and process recovery."""
import argparse
import asyncio
import contextlib
import importlib.util
import json
from pathlib import Path
import tempfile
import threading
import time


def fixture(name):
    spec = importlib.util.spec_from_file_location(name, Path(__file__).with_name(name + '.py'))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


async def compare(binaries, pairs):
    desktop, recovery = fixture('smoke-desktop'), fixture('smoke-recovery')
    with contextlib.ExitStack() as stack:
        provider = stack.enter_context(desktop.ThreadingHTTPServer(('127.0.0.1', 0), desktop.Provider))
        threading.Thread(target=provider.serve_forever, daemon=True).start()
        stack.callback(provider.shutdown)
        clients = {}
        for label, binary in binaries.items():
            home = stack.enter_context(tempfile.TemporaryDirectory(prefix='jeeves-chat-'))
            rpc = stack.enter_context(contextlib.closing(desktop.Rpc(binary, home)))
            rpc.call('model/save', dict(id='fixture', provider='ollama', model='fixture', smallModel='fixture',
                                        baseUrl=f'http://127.0.0.1:{provider.server_port}/v1', makeActive=True))
            rpc.call('config/write', {'patch': {'consolidateEvery': 1000}})
            clients[label] = rpc, rpc.call('session/main', {})['sessionId']

        for pair in range(pairs + 1):
            outputs = []
            for label in (list(binaries) if pair % 2 else reversed(binaries)):
                rpc, session = clients[label]
                start = time.perf_counter()
                first_delta = None
                def observe(event):
                    nonlocal first_delta
                    if event['type'] == 'textDelta' and first_delta is None:
                        first_delta = time.perf_counter()
                _, events = rpc.until(rpc.send('turn/start', dict(sessionId=session, message='hello fixture', stream=True)), observe)
                finished = time.perf_counter()
                assert first_delta is not None
                elapsed = dict(chat=finished-start, firstDelta=first_delta-start, streamTail=finished-first_delta)
                assert ''.join(e['delta'] for e in events if e['type'] == 'textDelta') == '桌面连接测试完成。'
                normal = await recovery.run_case(binaries[label], 'normal', None, timings=elapsed)
                baseline = dict(roundsUsed=normal['rounds'], spentTokens=normal['tokens'])
                resumed = await recovery.run_case(binaries[label], 'after_checkpoint', baseline, timings=elapsed)
                outputs.append([(r['status'], r['toolRequests'], r['effects'], r['rounds'], r['tokens'], r['checks'])
                                for r in (normal, resumed)])
                if pair:
                    print(json.dumps(dict(pair=pair, binary=label, milliseconds={
                        key: round(seconds * 1000, 3) for key, seconds in elapsed.items()
                    })), flush=True)
            assert outputs[0] == outputs[1], outputs


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('before', type=Path)
    parser.add_argument('after', type=Path)
    parser.add_argument('--pairs', type=int, default=20)
    args = parser.parse_args()
    if args.pairs < 1:
        parser.error('pairs must be positive')
    asyncio.run(compare(dict(before=args.before.resolve(), after=args.after.resolve()), args.pairs))
