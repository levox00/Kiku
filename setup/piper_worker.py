"""Persistent local Piper voice: JSON lines in, one PCM sentence out."""
import base64
import json
import sys
from pathlib import Path

sys.stdin.reconfigure(encoding='utf-8')
sys.stdout.reconfigure(encoding='utf-8')
from piper_tts import PiperVoice

voice = PiperVoice.load(str(Path(sys.argv[1]).resolve(strict=True)), use_cuda=False)
for line in sys.stdin:
    req = {}
    try:
        req = json.loads(line)
        chunks = list(voice.synthesize(req['text']))
        if not chunks or any(c.sample_width != 2 or c.sample_channels != 1 for c in chunks):
            raise RuntimeError('Piper returned invalid mono PCM16 audio.')
        rate = chunks[0].sample_rate
        if any(c.sample_rate != rate for c in chunks):
            raise RuntimeError('Piper changed sample rate during synthesis.')
        pcm = b''.join(c.audio_int16_bytes for c in chunks)
        if not pcm:
            raise RuntimeError('Piper returned no audio.')
        print(json.dumps({'id':req.get('id'), 'pcm':base64.b64encode(pcm).decode('ascii'), 'rate':rate, 'device':'cpu'}), flush=True)
    except Exception as exc:
        print(json.dumps({'id':req.get('id'), 'error':str(exc)[:250]}), flush=True)
