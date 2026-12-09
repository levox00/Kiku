"""CPU-only Kokoro 1.0 INT8 worker. One JSON request/response per sentence."""
import base64
import json
import sys
from pathlib import Path

sys.stdin.reconfigure(encoding='utf-8')
sys.stdout.reconfigure(encoding='utf-8')
import numpy as np
import sherpa_onnx

version = str(getattr(sherpa_onnx, '__version__', '0')).split('.')
if not version[0].isdigit() or int(version[0]) < 2:
    raise RuntimeError('Kokoro requires sherpa-onnx >= 2.0 in the TTS Python runtime.')
root = Path(sys.argv[1]).resolve(strict=True)
sid = int(sys.argv[2])
if sid not in (2, 3, 7):
    raise ValueError('This Kokoro voice is not an allowed English female preset.')
config = sherpa_onnx.OfflineTtsConfig(model=sherpa_onnx.OfflineTtsModelConfig(
    kokoro=sherpa_onnx.OfflineTtsKokoroModelConfig(
        model=str(root / 'model.int8.onnx'), voices=str(root / 'voices.bin'),
        tokens=str(root / 'tokens.txt'), lexicon=str(root / 'lexicon-us-en.txt')),
    num_threads=4, provider='cpu'))
if not config.validate():
    raise RuntimeError('Kokoro model configuration is invalid.')
tts = sherpa_onnx.OfflineTts(config)
for line in sys.stdin:
    req = {}
    try:
        req = json.loads(line)
        audio = tts.generate(req['text'], sid=sid, speed=1.0)
        if not len(audio.samples) or audio.sample_rate != 24000:
            raise RuntimeError('Kokoro produced invalid audio.')
        pcm = (np.clip(np.asarray(audio.samples), -1, 1) * 32767).astype('<i2').tobytes()
        print(json.dumps({'id':req.get('id'), 'pcm':base64.b64encode(pcm).decode('ascii'), 'device':'cpu'}), flush=True)
    except Exception as exc:
        print(json.dumps({'id':req.get('id'), 'error':str(exc)[:250]}), flush=True)
