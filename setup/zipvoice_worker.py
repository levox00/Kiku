"""Persistent local ZipVoice worker. One JSON request/response per sentence."""
import base64
import json
import sys
from pathlib import Path

sys.stdin.reconfigure(encoding='utf-8')
sys.stdout.reconfigure(encoding='utf-8')
import numpy as np
import sherpa_onnx
import soundfile as sf

model_dir, common = map(Path, sys.argv[1:3])
config = sherpa_onnx.OfflineTtsConfig(model=sherpa_onnx.OfflineTtsModelConfig(
    zipvoice=sherpa_onnx.OfflineTtsZipvoiceModelConfig(
        tokens=str(model_dir / 'tokens.txt'), encoder=str(model_dir / 'encoder.int8.onnx'),
        decoder=str(model_dir / 'decoder.int8.onnx'), vocoder=str(common / 'vocos_24khz.onnx'),
        data_dir=str(model_dir / 'espeak-ng-data'),
        lexicon=f"{model_dir / 'lexicon.txt'},{common / 'lexicon-en-us.txt'}"),
    num_threads=2, provider='cpu'))
if not config.validate():
    raise RuntimeError('ZipVoice model configuration is invalid')
tts = sherpa_onnx.OfflineTts(config)
for line in sys.stdin:
    req = {}
    try:
        req = json.loads(line)
        samples, rate = sf.read(req['path'], dtype='float32', always_2d=True)
        reference = samples.mean(axis=1)
        gen = sherpa_onnx.GenerationConfig()
        gen.reference_audio = reference
        gen.reference_sample_rate = rate
        gen.reference_text = req['transcript']
        gen.num_steps = 4
        audio = tts.generate(req['text'], gen)
        if not len(audio.samples) or audio.sample_rate != 24000:
            raise RuntimeError('ZipVoice produced invalid audio')
        pcm = (np.clip(np.asarray(audio.samples), -1, 1) * 32767).astype('<i2').tobytes()
        print(json.dumps({'id':req.get('id'), 'pcm':base64.b64encode(pcm).decode('ascii')}), flush=True)
    except Exception as exc:
        print(json.dumps({'id':req.get('id'), 'error':str(exc)[:250]}), flush=True)
