"""Read 24 kHz mono PCM and emit kept onsets from speech.cpp's Silero API."""
import array
import ctypes as c
import os
import sys


def stream(dll_path, model_path, threshold, minimum_ms):
    dll = c.CDLL(dll_path)
    ptr = c.c_void_p
    out_ptr = c.POINTER(ptr)

    def bind(name, result, *args):
        fn = getattr(dll, 'speech_' + name)
        fn.argtypes = args
        fn.restype = result
        return fn

    def call(fn, *args):
        if fn(*args) != 0:
            raise RuntimeError(f'{fn.__name__} failed')

    params_new = bind('load_params_new', c.c_int, out_ptr)
    params_free = bind('load_params_free', None, ptr)
    set_device = bind('load_params_set_device', c.c_int, ptr, c.c_char_p)
    set_threads = bind('load_params_set_threads', c.c_int, ptr, c.c_int)
    load = bind('model_load', c.c_int, c.c_char_p, ptr, out_ptr)
    free_model = bind('model_free', None, ptr)
    request_new = bind('request_new', c.c_int, ptr, out_ptr)
    free_request = bind('request_free', None, ptr)
    set_int = bind('request_set_int', c.c_int, ptr, c.c_int, c.c_int64)
    set_float = bind('request_set_float', c.c_int, ptr, c.c_int, c.c_double)
    start = bind('detection_start', c.c_int, ptr, c.c_int, out_ptr)
    push = bind('detection_push', c.c_int, ptr, c.POINTER(c.c_float), c.c_size_t)
    speaking = bind('detection_speaking', c.c_int, ptr, c.POINTER(c.c_double), c.POINTER(c.c_int))
    free_detection = bind('detection_free', None, ptr)
    params, model, request, detection = ptr(), ptr(), ptr(), ptr()

    try:
        call(params_new, c.byref(params))
        call(set_device, params, b'cpu')
        call(set_threads, params, 1)
        call(load, os.fsencode(model_path), params, c.byref(model))
        call(request_new, model, c.byref(request))
        # speech.h enumerates threshold, minimum speech, minimum silence and speech pad.
        call(set_float, request, 39, threshold)
        for option, milliseconds in [(40, minimum_ms), (41, 96), (42, 0)]:
            call(set_int, request, option, milliseconds)
        call(start, request, 24000, c.byref(detection))
        last_start = -1
        total_bytes = 0
        pcm_frame = c.c_float * 480
        while raw := sys.stdin.buffer.read(960):
            if len(raw) != 960:
                break
            pcm = array.array('h', raw)
            if sys.byteorder != 'little':
                pcm.byteswap()
            call(push, detection, pcm_frame(*(sample / 32768 for sample in pcm)), len(pcm))
            total_bytes += len(raw)
            position, kept = c.c_double(), c.c_int()
            if speaking(detection, c.byref(position), c.byref(kept)) and kept.value and position.value > last_start:
                last_start = position.value
                print(total_bytes, flush=True)
    finally:
        free_detection(detection)
        free_request(request)
        free_model(model)
        params_free(params)


if __name__ == '__main__':
    stream(sys.argv[1], sys.argv[2], float(sys.argv[3]) if len(sys.argv) > 3 else 0.4,
           int(sys.argv[4]) if len(sys.argv) > 4 else 32)
