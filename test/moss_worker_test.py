"""MOSS CPU adapter checks. No inference, model files or running worker."""
import base64
import gc
import importlib.util
from pathlib import Path
import sys
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch
import weakref

from setup.moss_worker import create_runtime, load_reference, synthesize


class FixtureRuntime:
    def __init__(self, *, model_dir, thread_count, output_dir):
        self.thread_count = thread_count
        self.ort_providers = ['CPUExecutionProvider']
        self.model_dir = Path(model_dir)


class MossWorker(unittest.TestCase):
    def test_cpu_options_and_invalid_provider(self):
        ort = SimpleNamespace(
            SessionOptions=SimpleNamespace, InferenceSession=Mock(),
            GraphOptimizationLevel=SimpleNamespace(ORT_ENABLE_ALL=42),
        )
        runtime = create_runtime(SimpleNamespace(OnnxTtsRuntime=FixtureRuntime), ort, 'fixture')
        self.assertIs(type(runtime)._load_reference_audio, load_reference)
        runtime._session(Path('sample.onnx'))
        call = ort.InferenceSession.call_args
        self.assertEqual(call.args, ('sample.onnx',))
        self.assertEqual(call.kwargs['providers'], ['CPUExecutionProvider'])
        options = call.kwargs['sess_options']
        self.assertFalse(options.enable_cpu_mem_arena)
        self.assertFalse(options.enable_mem_pattern)
        self.assertEqual(options.graph_optimization_level, 42)
        self.assertEqual((options.intra_op_num_threads, options.inter_op_num_threads), (2, 1))
        runtime.ort_providers = ['OtherExecutionProvider']
        with self.assertRaises(RuntimeError):
            runtime._session('unsupported')
        ort.InferenceSession.assert_called_once()

    @unittest.skipUnless(importlib.util.find_spec('onnxruntime'), 'needs the local ONNX Python environment')
    def test_vendor_session_factory_with_real_options_and_stubbed_inference(self):
        import onnxruntime as ort
        vendor = Path(__file__).resolve().parents[1] / 'vendor' / 'moss-tts-nano'
        with patch.object(sys, 'path', [str(vendor), *sys.path]):
            from ort_cpu_runtime import OrtCpuRuntime

        class FixtureOnnx(FixtureRuntime, OrtCpuRuntime):
            pass

        runtime = create_runtime(SimpleNamespace(OnnxTtsRuntime=FixtureOnnx), ort, 'fixture')
        runtime.tts_meta_path = runtime.codec_meta_path = runtime.model_dir / 'fixture.json'
        runtime.tts_meta = {'files': {k:k for k in (
            'prefill', 'decode_step', 'local_decoder', 'local_greedy_frame',
            'local_fixed_sampled_frame', 'local_cached_step')}}
        runtime.codec_meta = {'files': {k:k for k in ('encode', 'decode_full', 'decode_step')}}
        with patch.object(ort, 'InferenceSession') as fake:
            sessions = runtime._create_sessions()
        self.assertEqual(len(sessions), 9)
        self.assertEqual(fake.call_count, len(sessions))
        for call in fake.call_args_list:
            options = call.kwargs['sess_options']
            self.assertFalse(options.enable_cpu_mem_arena)
            self.assertFalse(options.enable_mem_pattern)
            self.assertTrue(options.enable_mem_reuse)
            self.assertEqual(options.graph_optimization_level, ort.GraphOptimizationLevel.ORT_ENABLE_ALL)
            self.assertEqual(call.kwargs['providers'], ['CPUExecutionProvider'])

    @unittest.skipUnless(importlib.util.find_spec('scipy'), 'needs the local TTS Python environment')
    def test_one_turn_does_not_retain_waveforms_or_reuse_an_old_reference(self):
        import numpy as np
        retained = []
        requests = []

        def fake(**kwargs):
            requests.append((kwargs['text'],kwargs['prompt_audio_path']))
            waveform = np.full((64, 2), len(requests) / 4, dtype=np.float32)
            retained.append(weakref.ref(waveform))
            return {'waveform':waveform, 'sample_rate':24000, 'chunk_results':[waveform]}

        runtime = SimpleNamespace(synthesize=fake)
        turns = [('One.', 'a.wav'), ('Two.', 'b.wav'), ('Three.', 'a.wav')]
        for index,(text,path) in enumerate(turns,1):
            response = synthesize(runtime, {'text':text, 'path':path})
            expected = np.full(64, int(index / 4 * 32767), dtype='<i2').tobytes()
            self.assertEqual(base64.b64decode(response),expected)
            gc.collect()
            self.assertTrue(all(ref() is None for ref in retained))
        self.assertEqual(requests,turns)


if __name__ == '__main__':
    unittest.main()
