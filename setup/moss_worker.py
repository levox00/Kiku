"""CPU MOSS ONNX worker. JSON lines in, 24 kHz mono PCM out."""
import base64
import json
import sys
import tempfile
import types
from pathlib import Path


def load_reference(self, path):
    import numpy as np
    import soundfile as sf
    from scipy.signal import resample_poly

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


def create_runtime(upstream, ort, model_dir):
    class StudioCpuRuntime(upstream.OnnxTtsRuntime):
        _load_reference_audio = load_reference

        def _session(self, path_value):
            # MOSS owns several long-lived sessions. Input lengths change each
            # turn. Avoid retaining each session's peak CPU workspace or plans
            # for previous shapes. Keep upstream compute and thread settings.
            if self.ort_providers != ['CPUExecutionProvider']:
                raise RuntimeError('The MOSS worker needs the CPU provider.')
            options = ort.SessionOptions()
            options.enable_cpu_mem_arena = False
            options.enable_mem_pattern = False
            options.graph_optimization_level = ort.GraphOptimizationLevel.ORT_ENABLE_ALL
            options.intra_op_num_threads = self.thread_count
            options.inter_op_num_threads = 1
            return ort.InferenceSession(str(path_value), sess_options=options, providers=self.ort_providers)

    return StudioCpuRuntime(model_dir=str(model_dir), thread_count=2, output_dir=tempfile.gettempdir())


def synthesize(tts, req):
    # Keep waveform, chunk results and intermediate arrays local to this turn.
    import numpy as np
    from scipy.signal import resample_poly

    result = tts.synthesize(text=req['text'], prompt_audio_path=req['path'],
                            enable_wetext=False, enable_normalize_tts_text=True)
    audio = np.asarray(result['waveform'], dtype=np.float32)
    if audio.ndim == 2:
        audio = audio.mean(axis=1)
    audio = resample_poly(audio, 24000, int(result['sample_rate']))
    if not len(audio):
        raise RuntimeError('MOSS produced empty audio')
    pcm = (np.clip(audio, -1, 1) * 32767).astype('<i2').tobytes()
    return base64.b64encode(pcm).decode('ascii')


def main():
    sys.stdin.reconfigure(encoding='utf-8')
    sys.stdout.reconfigure(encoding='utf-8')
    vendor, model_dir = map(Path, sys.argv[1:3])
    sys.path.insert(0, str(vendor))
    import onnxruntime as ort
    # The upstream loader imports Torch only for reference audio.
    sys.modules['torch'] = types.ModuleType('torch')
    sys.modules['torchaudio'] = types.ModuleType('torchaudio')
    try:
        import onnx_tts_runtime as upstream
    finally:
        del sys.modules['torch']
        del sys.modules['torchaudio']
    # The cascade consumes RAM directly instead of writing a WAV.
    upstream._write_waveform_to_wav = lambda path, waveform, rate: str(path)
    tts = create_runtime(upstream, ort, model_dir)
    for line in sys.stdin:
        req = {}
        try:
            req = json.loads(line)
            print(json.dumps({'id':req.get('id'), 'pcm':synthesize(tts, req)}), flush=True)
        except Exception as exc:
            print(json.dumps({'id':req.get('id'), 'error':str(exc)[:250]}), flush=True)


if __name__ == '__main__':
    main()
