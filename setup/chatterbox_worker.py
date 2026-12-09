"""Offline Chatterbox Turbo worker, JSON lines to mono 24 kHz PCM."""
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
    from chatterbox.tts_turbo import ChatterboxTurboTTS
    min_free = 4096 * 1024**2
    use_cuda = torch.cuda.is_available() and torch.cuda.mem_get_info()[0] >= min_free
    device = 'cuda' if use_cuda else 'cpu'
    if not use_cuda:
        torch.set_num_threads(4)
    tts = ChatterboxTurboTTS.from_local(str(model_dir), device=device)
for line in sys.stdin:
    req = {}
    try:
        req = json.loads(line)
        with contextlib.redirect_stdout(sys.stderr), torch.inference_mode():
            wave = tts.generate(req['text'], audio_prompt_path=req['path'])
        samples = wave.detach().float().cpu().numpy()
        if samples.ndim > 1:
            samples = samples.mean(axis=0)
        samples = np.asarray(samples,dtype=np.float32).reshape(-1)
        rate = int(tts.sr)
        if rate != 24000:
            from scipy.signal import resample_poly
            import math
            factor = math.gcd(rate,24000)
            samples = resample_poly(samples,24000//factor,rate//factor)
        if not samples.size:
            raise RuntimeError('Chatterbox Turbo returned no audio.')
        pcm = (np.clip(samples,-1.0,1.0)*32767).astype('<i2').tobytes()
        print(json.dumps({'id':req.get('id'), 'pcm':base64.b64encode(pcm).decode('ascii'),'device':device}),flush=True)
    except Exception as exc:
        print(json.dumps({'id':req.get('id'), 'error':str(exc)[:250]}),flush=True)
