"""Single-flight, offline VoxCPM2 worker. JSON lines in, 48 kHz mono PCM out."""
import base64
import contextlib
import json
import os
from pathlib import Path
import queue
import sys
import threading
from unittest.mock import patch


class VoiceError(Exception):
    """Messages safe to show in Studio, without paths or user text."""


@contextlib.contextmanager
def staged_weights(torch, model_type, config_type):
    """Avoid allocating random FP32 copies of the large BF16 checkpoint matrices.

    The adapter is scoped to the pinned VoxCPM2 constructor in this isolated
    process. The audio VAE and non-linear modules use the upstream loader.
    """
    nn = torch.nn
    initialize = model_type.__init__
    load = model_type.load_state_dict
    parse = config_type.model_validate_json

    def bounded(*args, **kwargs):
        config = parse(*args, **kwargs)
        return config.model_copy(update={'max_length': min(config.max_length, 2048)})

    def empty(cls):
        original = cls.__init__

        def create(self, *args, **kwargs):
            if kwargs.get('device') is not None:
                raise VoiceError('Unsupported VoxCPM2 runtime. Run the runtime installer again.')
            original(self, *args, **dict(kwargs, device='meta'))

        return create

    def build(self, *args, **kwargs):
        with patch.object(nn.Linear, '__init__', empty(nn.Linear)), \
                patch.object(nn.Embedding, '__init__', empty(nn.Embedding)):
            initialize(self, *args, **kwargs)

    def bind(self, state, *args, **kwargs):
        staged = []
        for key, parameter in self.named_parameters():
            if not parameter.is_meta:
                continue
            module_name, attribute = key.rsplit('.', 1)
            module = self.get_submodule(module_name)
            value = state.get(key)
            if (not isinstance(module, (nn.Linear, nn.Embedding)) or value is None
                    or value.device.type != 'cpu' or value.shape != parameter.shape
                    or value.dtype != parameter.dtype or value.dtype != torch.bfloat16):
                raise VoiceError('Incompatible VoxCPM2 weights. Verify the model in Studio.')
            staged.append((module, attribute, nn.Parameter(value, requires_grad=False)))
        if not staged:
            raise VoiceError('Unexpected VoxCPM2 architecture.')
        for module, attribute, parameter in staged:
            setattr(module, attribute, parameter)
        result = load(self, state, *args, **kwargs)
        if (result.missing_keys or result.unexpected_keys
                or any(t.is_meta for t in (*self.parameters(), *self.buffers()))):
            raise VoiceError('Incomplete VoxCPM2 checkpoint. Verify the model in Studio.')
        return result

    with patch.object(config_type, 'model_validate_json', side_effect=bounded), \
            patch.object(model_type, '__init__', build), patch.object(model_type, 'load_state_dict', bind):
        yield


def load_voice(directory, free_mb):
    import torch
    from voxcpm.model.voxcpm2 import VoxCPM2Model, VoxCPMConfig

    if not torch.cuda.is_available() or not torch.cuda.is_bf16_supported(including_emulation=False):
        raise VoiceError('Select a BF16-capable NVIDIA GPU or another voice.')
    if torch.cuda.mem_get_info()[0] < free_mb * 1024**2:
        raise VoiceError(f'Free at least {free_mb} MiB of GPU memory before loading this voice.')
    torch.set_num_threads(4)
    with torch.inference_mode(), staged_weights(torch, VoxCPM2Model, VoxCPMConfig):
        model = VoxCPM2Model.from_local(str(directory), device='cuda:0', optimize=False)
    if model.sample_rate != 48000:
        raise VoiceError('VoxCPM2 must provide 48 kHz audio.')
    return model


def prepare(request):
    text = request.get('text')
    if not isinstance(text, str) or not text.strip() or len(text) > 2000:
        raise VoiceError('Enter a shorter non-empty sentence.')
    if request.get('language', 'auto') not in ('auto', 'de', 'en', 'es', 'fr', 'ja', 'ko', 'pt', 'ru', 'zh'):
        raise VoiceError('Unsupported VoxCPM2 language.')
    # VoxCPM2 infers the language from text. A parenthesized description
    # conditions a designed voice. Cloning never falls back to another voice.
    if 'path' in request:
        if 'prompt' in request:
            raise VoiceError('Select either a voice description or a reference.')
        path = Path(request['path'])
        if not path.is_file() or path.suffix.lower() != '.wav' or path.stat().st_size > 20 * 1024**2:
            raise VoiceError('Choose a local reference WAV up to 20 MB.')
        return text.strip(), path
    prompt = request.get('prompt')
    if not isinstance(prompt, str) or not prompt.strip() or len(prompt) > 1000:
        raise VoiceError('Choose a voice description up to 1000 characters.')
    description = ' '.join(prompt.replace('(', ' ').replace(')', ' ').split())
    if not description:
        raise VoiceError('Enter a voice description.')
    return f'({description}){text.strip()}', None


class Synthesizer:
    def __init__(self, model):
        self.model = model
        self.reference = None
        self.cache = None

    def chunks(self, request, cancelled):
        import numpy as np
        import torch

        target, path = prepare(request)
        with torch.inference_mode():
            if path:
                stat = path.stat()
                reference = (path, stat.st_mtime_ns, stat.st_size)
                if self.reference != reference:
                    import soundfile as sf
                    if not 1 <= sf.info(str(path)).duration <= 30:
                        raise VoiceError('Choose a reference WAV between 1 and 30 seconds.')
                    self.cache = self.model.build_prompt_cache(reference_wav_path=str(path))
                    self.reference = reference
            else:
                self.reference = self.cache = None
            if cancelled.is_set():
                return
            ref_length = len(self.cache['ref_audio_feat']) if self.cache else 0
            capacity = self.model.config.max_length - ref_length - len(self.model.text_tokenizer(target)) - 16
            if capacity < 200:
                raise VoiceError('Shorten the sentence or voice description.')
            stream = self.model.generate_with_prompt_cache_streaming(
                target_text=target, prompt_cache=self.cache, cfg_value=2.0,
                inference_timesteps=10, max_len=min(capacity, 500), retry_badcase=False,
            )
            with contextlib.closing(stream):
                while not cancelled.is_set():
                    packet = next(stream, None)
                    if packet is None or cancelled.is_set():
                        return
                    audio = packet[0].detach().float().cpu().numpy().reshape(-1)
                    if not audio.size or not np.isfinite(audio).all():
                        raise VoiceError('VoxCPM2 produced invalid audio.')
                    yield (np.clip(audio, -1.0, 32767 / 32768) * 32768).astype('<i2').tobytes()


def serve(source, emit, synth):
    """The input loop can interrupt generation between two audio chunks."""
    jobs = queue.Queue(maxsize=1)
    pending = {}
    lock = threading.Lock()

    def run():
        while (item := jobs.get()) is not None:
            request, cancelled = item
            key = request['id']
            result = {'id': key, 'done': True}
            try:
                if not cancelled.is_set():
                    with contextlib.closing(synth.chunks(request, cancelled)) as packets:
                        for seq, pcm in enumerate(packets):
                            if cancelled.is_set():
                                break
                            emit({'id': key, 'seq': seq, 'rate': 48000, 'device': 'cuda:0',
                                  'pcm': base64.b64encode(pcm).decode('ascii')})
            except VoiceError as exc:
                result = {'id': key, 'error': str(exc)}
            except Exception:
                result = {'id': key, 'error': 'VoxCPM2 failed. Check the reference and available GPU memory.'}
            finally:
                with lock:
                    pending.pop(key, None)
            emit(result)

    worker = threading.Thread(target=run)
    worker.start()
    try:
        for line in source:
            request = json.loads(line)
            key = request['id']
            if type(key) is not int:
                raise VoiceError('Invalid request ID.')
            with lock:
                if request.get('cancel'):
                    if key in pending:
                        pending[key].set()
                    continue
                if pending:
                    raise VoiceError('Only one voice job can run at a time.')
                pending[key] = cancelled = threading.Event()
            jobs.put((request, cancelled))
    finally:
        jobs.put(None)
        worker.join()


def main():
    os.environ.update(HF_HUB_OFFLINE='1', TRANSFORMERS_OFFLINE='1', TOKENIZERS_PARALLELISM='false')
    sys.stdin.reconfigure(encoding='utf-8')
    sys.stdout.reconfigure(encoding='utf-8')
    output = sys.stdout

    def emit(message):
        print(json.dumps(message), file=output, flush=True)

    with contextlib.redirect_stdout(sys.stderr):
        voice = load_voice(Path(sys.argv[1]).resolve(strict=True), int(sys.argv[2]))
        serve(sys.stdin, emit, Synthesizer(voice))


if __name__ == '__main__':
    try:
        main()
    except VoiceError as error:
        sys.exit(f'VoxCPM2: {error}')
    except Exception:
        sys.exit('VoxCPM2: Check the local model files and the VoxCPM2 runtime installation.')
