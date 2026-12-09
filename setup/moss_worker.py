"""CPU MOSS ONNX worker. JSON lines in, 24 kHz mono PCM out."""
import base64
import json
import sys
import tempfile
import types
from pathlib import Path

sys.stdin.reconfigure(encoding='utf-8')
sys.stdout.reconfigure(encoding='utf-8')
vendor, model_dir = map(Path, sys.argv[1:3])
sys.path.insert(0, str(vendor))
# Upstream's ONNX runtime imports torch/torchaudio solely for its reference
# loader. Replace that loader with soundfile + scipy so this CPU path does not
# install or import a second PyTorch distribution.
import numpy as np
import soundfile as sf
from scipy.signal import resample_poly
sys.modules['torch'] = types.ModuleType('torch')
sys.modules['torchaudio'] = types.ModuleType('torchaudio')
import onnx_tts_runtime as upstream
del sys.modules['torch']
del sys.modules['torchaudio']

def load_reference(self, path):
    samples, rate = sf.read(path, dtype='float32', always_2d=True)
    target_rate = int(self.codec_meta['codec_config']['sample_rate'])
    if rate != target_rate:
        samples = resample_poly(samples, target_rate, rate, axis=0)
    channels = int(self.codec_meta['codec_config']['channels'])
    if samples.shape[1] == 1 and channels == 2:
        samples = np.repeat(samples, 2, axis=1)
    elif samples.shape[1] > 1 and channels == 1:
        samples = samples.mean(axis=1, keepdims=True)
    elif samples.shape[1] != channels:
        raise ValueError('Unsupported reference audio channels')
    return samples.T[None, :, :].astype(np.float32, copy=False)

upstream.OnnxTtsRuntime._load_reference_audio = load_reference
# synthesize normally writes a WAV; the cascade consumes RAM directly instead.
upstream._write_waveform_to_wav = lambda path, waveform, rate: str(path)
tts = upstream.OnnxTtsRuntime(model_dir=str(model_dir), thread_count=2, output_dir=tempfile.gettempdir())
for line in sys.stdin:
    req = {}
    try:
        req = json.loads(line)
        result = tts.synthesize(text=req['text'], prompt_audio_path=req['path'],
                                enable_wetext=False, enable_normalize_tts_text=True)
        audio = np.asarray(result['waveform'], dtype=np.float32)
        if audio.ndim == 2:
            audio = audio.mean(axis=1)
        audio = resample_poly(audio, 24000, int(result['sample_rate']))
        if not len(audio):
            raise RuntimeError('MOSS produced empty audio')
        pcm = (np.clip(audio, -1, 1) * 32767).astype('<i2').tobytes()
        print(json.dumps({'id':req.get('id'), 'pcm':base64.b64encode(pcm).decode('ascii')}), flush=True)
    except Exception as exc:
        print(json.dumps({'id':req.get('id'), 'error':str(exc)[:250]}), flush=True)
