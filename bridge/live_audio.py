"""Local Haru websocket codec bridge. No model loads, recordings or transcripts.
stdin / stdout: little-endian 24 kHz mono signed PCM16. stderr: control markers.
The JavaScript host owns Discord, profile selection, session lifetime and pacing.
"""
import asyncio
import sys
import os
import threading
from urllib.parse import urlsplit, parse_qs

import aiohttp
import numpy as np
import sphn

RATE = 24000
FRAME_BYTES = 3200 * 2


def marker(value):
    print(value, file=sys.stderr, flush=True)


def validate_url(url):
    parsed = urlsplit(url)
    if (parsed.scheme != "ws" or parsed.hostname != "127.0.0.1"
            or parsed.port != 8998 or parsed.username or parsed.password
            or parsed.path != "/api/chat" or parsed.fragment
            or set(parse_qs(parsed.query)) != {"session_id"}
            or len(parse_qs(parsed.query)["session_id"]) != 1):
        raise ValueError("Invalid local Haru websocket")
    return url


def input_reader(loop, queue):
    # Windows does not support asyncio's connect_read_pipe for ordinary pipes.
    # A daemon thread is interrupted by the parent closing stdin or terminating us.
    try:
        while True:
            data = bytearray()
            while len(data) < FRAME_BYTES:
                block = os.read(sys.stdin.fileno(), FRAME_BYTES - len(data))
                if not block:
                    asyncio.run_coroutine_threadsafe(queue.put(None), loop).result()
                    return
                data.extend(block)
            asyncio.run_coroutine_threadsafe(queue.put(bytes(data)), loop).result()
    except (OSError, RuntimeError, asyncio.CancelledError):
        return


async def stream(url):
    async with aiohttp.ClientSession(trust_env=False) as http:
        async with http.ws_connect(validate_url(url), max_msg_size=1024 * 1024) as ws:
            reader = sphn.OpusStreamReader(RATE)
            writer = sphn.OpusStreamWriter(RATE)
            queue = asyncio.Queue(maxsize=6)
            ready = asyncio.Event()
            async def receive():
                while True:
                    msg = await ws.receive(timeout=20)
                    if msg.type in (aiohttp.WSMsgType.CLOSE, aiohttp.WSMsgType.CLOSED, aiohttp.WSMsgType.CLOSING, aiohttp.WSMsgType.ERROR):
                        raise ConnectionError("Haru ended the live session")
                    if msg.type != aiohttp.WSMsgType.BINARY or not msg.data:
                        continue
                    kind, body = msg.data[0], msg.data[1:]
                    if kind == 0:
                        if not ready.is_set():
                            ready.set()
                            marker("HARU_LIVE_READY")
                    elif kind == 1 and body:
                        if not ready.is_set():
                            raise ValueError("Audio received before handshake")
                        audio = reader.append_bytes(body)
                        if audio is not None and audio.size:
                            pcm = np.clip(np.asarray(audio, dtype=np.float32).reshape(-1), -1.0, 32767 / 32768)
                            sys.stdout.buffer.write((pcm * 32768).astype("<i2").tobytes())
                            sys.stdout.buffer.flush()
                    elif kind == 2 and body.startswith(b"[error]"):
                        # Do not log model text or session IDs.
                        raise RuntimeError("Haru rejected the live session")
                    # Text frames and ping messages are not retained.
            async def send():
                await asyncio.wait_for(ready.wait(), timeout=45)
                threading.Thread(target=input_reader, args=(asyncio.get_running_loop(), queue), daemon=True).start()
                while True:
                    data = await queue.get()
                    if data is None:
                        return
                    pcm = np.frombuffer(data, dtype="<i2").astype(np.float32) / 32768.0
                    pages = writer.append_pcm(pcm)
                    if pages:
                        await ws.send_bytes(b"\x01" + pages)
            tasks = [asyncio.create_task(receive()), asyncio.create_task(send())]
            try:
                done, pending = await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
                for task in done:
                    task.result()
            finally:
                for task in tasks:
                    task.cancel()
                await asyncio.gather(*tasks, return_exceptions=True)


if __name__ == "__main__":
    try:
        if os.name == "nt":
            import msvcrt
            msvcrt.setmode(sys.stdin.fileno(), os.O_BINARY)
            msvcrt.setmode(sys.stdout.fileno(), os.O_BINARY)
        asyncio.run(stream(sys.argv[1]))
    except (Exception, KeyboardInterrupt) as exc:
        # Print only a bounded error class, never transcript, credentials or URLs.
        marker("HARU_LIVE_ERROR " + type(exc).__name__)
        sys.exit(1)
