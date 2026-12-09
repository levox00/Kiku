"""Local Qwen3-TTS Base voice-cloning worker. JSON lines -> 24 kHz mono PCM.

One sentence is synthesized at a time; the official generate_voice_clone API
is not presented as token-streaming. Model files must already exist locally.
"""
import base64
import contextlib
import json
import os
import sys
from pathlib import Path

os.environ['HF_HUB_OFFLINE'] = '1'
os.environ['TRANSFORMERS_OFFLINE'] = '1'
sys.stdin.reconfigure(encoding='utf-8')
sys.stdout.reconfigure(encoding='utf-8')
model_dir = Path(sys.argv[1]).resolve(strict=True)
with contextlib.redirect_stdout(sys.stderr):
    import numpy as np
    import torch
    from qwen_tts import Qwen3TTSModel
    # Leave existing allocations alone. Prefer CPU when GPU headroom is low.
    min_free_mb = int(sys.argv[2]) if len(sys.argv) > 2 else 3072
    use_cuda = torch.cuda.is_available() and torch.cuda.mem_get_info()[0] >= min_free_mb * 1024**2
    device = 'cuda:0' if use_cuda else 'cpu'
    if not use_cuda:
        torch.set_num_threads(4)
        torch.set_num_interop_threads(2)
    dtype = torch.bfloat16 if use_cuda and torch.cuda.is_bf16_supported() else (torch.float16 if use_cuda else torch.float32)
    tts = Qwen3TTSModel.from_pretrained(str(model_dir), device_map=device, dtype=dtype, attn_implementation='sdpa')

for line in sys.stdin:
    req = {}
    try:
        req = json.loads(line)
        languages = {'auto':'Auto', 'de':'German', 'en':'English', 'es':'Spanish', 'fr':'French', 'ja':'Japanese', 'ko':'Korean', 'pt':'Portuguese', 'ru':'Russian', 'zh':'Chinese'}
        language = languages.get(str(req.get('language', 'auto')).lower())
        if language is None:
            raise ValueError('Unsupported Qwen TTS language.')
        with contextlib.redirect_stdout(sys.stderr), torch.inference_mode():
            if 'prompt' in req:
                prompt = str(req['prompt']).strip()
                if not prompt:
                    raise ValueError('A voice description is required.')
                waves, rate = tts.generate_voice_design(text=req['text'], language=language, instruct=prompt)
            else:
                transcript = str(req.get('transcript', '')).strip()
                if not transcript:
                    raise ValueError('Qwen3-TTS requires the transcript of the selected reference.')
                waves, rate = tts.generate_voice_clone(text=req['text'], language=language, ref_audio=req['path'], ref_text=transcript)
        audio = np.asarray(waves[0], dtype=np.float32)
        if audio.ndim > 1:
            audio = audio.mean(axis=-1)
        if int(rate) != 24000:
            from scipy.signal import resample_poly
            import math
            factor = math.gcd(int(rate), 24000)
            audio = resample_poly(audio, 24000 // factor, int(rate) // factor)
        if not audio.size:
            raise RuntimeError('Qwen3-TTS returned no audio.')
        pcm = (np.clip(audio, -1.0, 1.0) * 32767).astype('<i2').tobytes()
        print(json.dumps({'id':req.get('id'), 'pcm':base64.b64encode(pcm).decode('ascii'), 'device':device}), flush=True)
    except Exception as exc:
        print(json.dumps({'id':req.get('id'), 'error':str(exc)[:250]}), flush=True)
