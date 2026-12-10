"""Persistent local Piper voice: JSON lines in, one PCM sentence out."""
import base64
import json
import os
import sys
from pathlib import Path

import onnxruntime as ort
from piper_tts import PiperVoice
from piper_tts.config import PiperConfig

sys.stdin.reconfigure(encoding='utf-8')
sys.stdout.reconfigure(encoding='utf-8')

model = Path(sys.argv[1]).resolve(strict=True)
with model.with_suffix(model.suffix + '.json').open(encoding='utf-8') as config_file:
    config = PiperConfig.from_dict(json.load(config_file))

# Keep CPU capacity for the recognizer and Brain while this voice stays loaded.
options = ort.SessionOptions()
options.intra_op_num_threads = min(4, os.cpu_count() or 1)
options.inter_op_num_threads = 1
options.add_session_config_entry('session.intra_op.allow_spinning', '0')
options.add_session_config_entry('session.inter_op.allow_spinning', '0')
voice = PiperVoice(config=config, session=ort.InferenceSession(str(model), options, providers=['CPUExecutionProvider']))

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
