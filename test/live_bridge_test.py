"""Local websocket/pipe smoke test. Uses genuine sphn if installed, otherwise an explicit
PCM-only codec mock. No Discord, credentials, microphone or Haru model is needed.
Run from the project root using the installed .venv Python.
"""
import asyncio
import importlib.util
import math
import os
from pathlib import Path
import sys
import tempfile

from aiohttp import web
import numpy as np

ROOT = Path(__file__).resolve().parents[1]
REAL_CODEC = importlib.util.find_spec("sphn") is not None


async def test_transport():
    n_frames = 10
    pcm = (np.sin(np.arange(3200 * n_frames) * (2 * math.pi * 440 / 24000)) * 10000).astype("<i2").tobytes()
    received = 0
    async def chat(request):
        nonlocal received
        assert request.query['session_id'] == 'test'
        ws = web.WebSocketResponse()
        await ws.prepare(request)
        await ws.send_bytes(b'\x00')
        await ws.send_bytes(b'\x06')
        await ws.send_bytes(b'\x02private synthetic test text')
        async for message in ws:
            assert message.data[0] == 1
            received += 1
            # Echo the codec's stream; this checks codec interoperability and transport,
            # not that a model is generating a reply.
            await ws.send_bytes(message.data)
        return ws
    app = web.Application()
    app.router.add_get('/api/chat', chat)
    runner = web.AppRunner(app)
    await runner.setup()
    site = web.TCPSite(runner, '127.0.0.1', 0)
    await site.start()
    port = site._server.sockets[0].getsockname()[1]
    proc = None
    try:
        with tempfile.TemporaryDirectory() as temp:
            if not REAL_CODEC:
                Path(temp, 'sphn.py').write_text('''import numpy as np\nclass OpusStreamReader:\n def __init__(self, rate): assert rate == 24000\n def append_bytes(self, data): return np.frombuffer(data, dtype='<f4')\nclass OpusStreamWriter:\n def __init__(self, rate): assert rate == 24000\n def append_pcm(self, data): return np.asarray(data, dtype='<f4').tobytes()\n''')
            env = dict(os.environ)
            env['PYTHONPATH'] = str(ROOT / 'bridge') + os.pathsep + temp
            # Allow the mock server's ephemeral port only in the test child. Validate
            # the real endpoint rules before replacing that guard for the smoke test.
            wrapper = """import asyncio, os, sys
import live_audio as m
assert m.validate_url('ws://127.0.0.1:8998/api/chat?session_id=test')
for url in ('ws://example.com:8998/api/chat?session_id=test','ws://127.0.0.1:8999/api/chat?session_id=test','ws://127.0.0.1:8998/other?session_id=test'):
 try: m.validate_url(url)
 except ValueError: pass
 else: raise AssertionError('unsafe endpoint accepted')
m.validate_url=lambda u: u
if os.name == 'nt':
 import msvcrt
 msvcrt.setmode(sys.stdin.fileno(), os.O_BINARY)
 msvcrt.setmode(sys.stdout.fileno(), os.O_BINARY)
asyncio.run(m.stream(sys.argv[1]))
"""
            proc = await asyncio.create_subprocess_exec(sys.executable, '-u', '-c', wrapper, f'ws://127.0.0.1:{port}/api/chat?session_id=test', stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE, env=env)
            async def ready():
                while True:
                    line = await proc.stderr.readline()
                    if not line:
                        raise RuntimeError('Bridge closed before handshake')
                    if line.strip() == b'HARU_LIVE_READY':
                        return
            await asyncio.wait_for(ready(), 15)
            proc.stdin.write(pcm)
            await proc.stdin.drain()
            output = await asyncio.wait_for(proc.stdout.readexactly(6400), 15)
            samples = np.frombuffer(output, dtype='<i2').astype(np.float32)
            assert received > 0 and np.sqrt(np.mean(samples**2)) > 100, 'No audio returned'
            proc.stdin.close()
            # Drain stdout to allow the child to shut down even with buffered output.
            await asyncio.wait_for(proc.stdout.read(), 15)
            assert await asyncio.wait_for(proc.wait(), 10) == 0
            assert b'private synthetic test text' not in await proc.stderr.read()
        print('PASS: websocket handshake, duplex PCM pipes, endpoint validation, clean EOF, no transcript logging. Codec: ' + ('real sphn' if REAL_CODEC else 'mock (real sphn unavailable)'))
    finally:
        if proc and proc.returncode is None:
            proc.kill()
            await proc.wait()
        await runner.cleanup()


if __name__ == '__main__':
    asyncio.run(test_transport())
