"""Local CPU Cohere Nano worker for transcribe.cpp 0.6.0."""
import ctypes as c
from collections import deque
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import json
import os
from pathlib import Path
import sys
import threading

import numpy as np
from scipy.signal import resample_poly

from streaming_vad import stream


POST_ROLL_MS = 80
ptr = c.c_void_p
intp = c.c_int
charp = c.c_char_p
floatp = c.POINTER(c.c_float)


class BackendParams(c.Structure):
    _fields_ = [('size', c.c_uint64), ('directory', charp), ('allowed', c.c_uint32)]


class ModelParams(c.Structure):
    _fields_ = [('size', c.c_uint64), ('backend', intp), ('device', ptr),
                ('no_mmap', c.c_bool), ('metadata_only', c.c_bool)]


class SessionParams(c.Structure):
    _fields_ = [('size', c.c_uint64), ('threads', intp), ('kv', intp), ('context', c.c_int32)]


class RunParams(c.Structure):
    _fields_ = [('size', c.c_uint64), ('task', intp), ('timestamps', intp), ('pnc', intp),
                ('itn', intp), ('diarize', intp), ('language', charp), ('target', charp),
                ('special', c.c_bool), ('family', ptr), ('draft', c.c_int32),
                ('vocabulary', ptr), ('n_vocabulary', c.c_int32), ('prompt', charp),
                ('prefix', charp), ('style', intp)]


class Decoder:
    def __init__(self, resources, directory, model_path, language):
        resources.enter_context(os.add_dll_directory(str(directory)))
        dll = c.CDLL(str(directory / 'transcribe.dll'))

        def bind(name, result, *types):
            function = getattr(dll, 'transcribe_' + name)
            function.restype = result
            function.argtypes = types
            return function

        def init(name, kind):
            params = kind()
            bind(name + '_params_init', None, c.POINTER(kind))(c.byref(params))
            return params

        status_string = bind('status_string', charp, intp)

        def check(result):
            if result:
                raise RuntimeError(status_string(result).decode('utf-8', 'replace'))

        self.check = check
        backend = init('backend_init', BackendParams)
        backend.directory = os.fsencode(directory)
        backend.allowed = 1  # CPU only.
        check(bind('init_backends_ex', intp, c.POINTER(BackendParams))(c.byref(backend)))
        model_params = init('model_load', ModelParams)
        model_params.backend = 1
        model, self.session = ptr(), ptr()
        check(bind('model_load_file', intp, charp, c.POINTER(ModelParams), c.POINTER(ptr))(
            os.fsencode(model_path), c.byref(model_params), c.byref(model)))
        resources.callback(bind('model_free', None, ptr), model)
        session_params = init('session', SessionParams)
        session_params.threads = 2
        check(bind('session_init', intp, ptr, c.POINTER(SessionParams), c.POINTER(ptr))(
            model, c.byref(session_params), c.byref(self.session)))
        resources.callback(bind('session_free', None, ptr), self.session)
        self.params = init('run', RunParams)
        self.params.language = language.encode('ascii')
        self.params.timestamps = 0
        self.params.style = 2
        self.run = bind('run', intp, ptr, floatp, intp, c.POINTER(RunParams))
        self.full_text = bind('full_text', charp, ptr)

    def decode(self, raw):
        pcm = np.frombuffer(raw, dtype='<i2').astype(np.float32) / 32768
        samples = np.ascontiguousarray(np.clip(resample_poly(pcm, 2, 3), -1, 1), dtype=np.float32)
        self.check(self.run(self.session, samples.ctypes.data_as(floatp), len(samples), c.byref(self.params)))
        return (self.full_text(self.session) or b'').decode('utf-8', 'replace').strip()


class Endpoint:
    def __init__(self, decoder, executor):
        self.decoder, self.executor = decoder, executor
        self.frames = deque(maxlen=1500)  # 30 seconds at 20 ms per frame.
        self.frame_count = 0
        self.speculative = None
        self.draft_key = None
        self.pending = 0
        self.lock = threading.Lock()
        self.output_lock = threading.Lock()

    def emit(self, event_type, **fields):
        with self.output_lock:
            print(json.dumps({'type': event_type, **fields}), flush=True)

    def ready(self):
        self.emit('ready')

    def frame(self, raw):
        self.frames.append(raw)
        self.frame_count += 1

    def started(self, start_ms):
        self.emit('speech_started', item_id=str(start_ms), audio_start_ms=start_ms)

    def submit(self, start_ms, end_ms):
        first = max(0, (start_ms - 160) // 20)
        last = min(self.frame_count, (end_ms + POST_ROLL_MS + 19) // 20)
        base = self.frame_count - len(self.frames)
        if first < base or last <= first:
            raise RuntimeError('Speech fell outside the retained audio window.')
        pcm = b''.join(list(self.frames)[first - base:last - base])
        return self.executor.submit(self.decoder.decode, pcm)

    def candidate(self, start_ms, end_ms, publish=False):
        """Return whether the decoder accepted this region for inference."""
        key = (start_ms, end_ms)
        with self.lock:
            if self.pending or (self.speculative and not self.speculative[1].done()):
                return False
            future = self.submit(*key)
            self.speculative = (key, future)
            self.draft_key = key if publish else None
        if publish:
            future.add_done_callback(lambda completed: self.publish_candidate(key, completed))
        return True

    def publish_candidate(self, key, future):
        try:
            text = future.result()
        except Exception:
            return
        with self.lock:
            if self.draft_key == key and text:
                self.emit('transcription.candidate', audio_start_ms=key[0], audio_end_ms=key[1], text=text)

    def revoke(self, key):
        with self.lock:
            if self.draft_key == key:
                self.draft_key = None
                self.emit('transcription.candidate_revoked', audio_start_ms=key[0], audio_end_ms=key[1])

    def confirmed(self, start_ms, end_ms):
        with self.lock:
            if self.pending >= 2:
                raise RuntimeError('Cohere could not keep up with confirmed speech.')
            self.pending += 1
            self.draft_key = None
        key = (start_ms, end_ms)
        future = self.speculative[1] if self.speculative and self.speculative[0] == key else self.submit(*key)
        self.speculative = None
        item = str(start_ms)
        self.emit('speech_stopped', item_id=item, audio_end_ms=end_ms)
        future.add_done_callback(lambda completed: self.finish(completed, item, start_ms, end_ms))

    def finish(self, future, item, start_ms, end_ms):
        try:
            self.emit('transcription.final', item_id=item, audio_start_ms=start_ms,
                      audio_end_ms=end_ms, text=future.result())
        except Exception:
            self.emit('error', error='Cohere could not transcribe the confirmed segment.')
        finally:
            with self.lock:
                self.pending -= 1


def main():
    directory, model_path, vad_library, vad_model, language = sys.argv[1:]
    with ExitStack() as resources:
        decoder = Decoder(resources, Path(directory), model_path, language)
        executor = resources.enter_context(ThreadPoolExecutor(max_workers=1))
        if os.environ.get('KIKU_COHERE_PRIME_DECODER') == '1':
            # Prime native inference with generated silence while Silero starts
            # listening. A live decode shares the same serialized session.
            executor.submit(decoder.decode, bytes(57_600))  # 1.2 s, 24 kHz mono PCM16.
        # Allow a draft once the decoder has its full post-roll.
        short_candidate_ms = POST_ROLL_MS if os.environ.get('KIKU_COHERE_DIALOG_DRAFT') == '1' else None
        stream(vad_library, vad_model, 0.4, 32, Endpoint(decoder, executor), short_candidate_ms=short_candidate_ms)


if __name__ == '__main__':
    main()
