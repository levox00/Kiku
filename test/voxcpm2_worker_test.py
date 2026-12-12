"""VoxCPM2 protocol checks. No checkpoint, CUDA or network access."""
import importlib.util
import json
from pathlib import Path
import tempfile
import threading
from types import SimpleNamespace
import unittest
import wave

from setup.voxcpm2_worker import Synthesizer, VoiceError, prepare, serve, staged_weights


class Protocol(unittest.TestCase):
    def test_design(self):
        req = {'text': 'Hallo!', 'prompt': 'Clear, (gentle)', 'language': 'de'}
        self.assertEqual(prepare(req), ('(Clear, gentle)Hallo!', None))
        for edit in ({'prompt': '  '}, {'text': ''}, {'path': 'x.wav'}, {'language': 'unsupported'}):
            with self.assertRaises(VoiceError):
                prepare({**req, **edit})

    def test_missing_reference_cannot_silently_change_voice(self):
        with self.assertRaises(VoiceError):
            prepare({'text': 'Hey.', 'path': 'missing-reference.wav'})

    def test_stream_cancel_then_reuse(self):
        first = threading.Event()
        done = threading.Event()
        messages = []

        def emit(msg):
            messages.append(msg)
            if msg.get('pcm'):
                first.set()
            if msg.get('done'):
                done.set()

        def source():
            yield json.dumps({'id': 1})
            self.assertTrue(first.wait(3))
            yield json.dumps({'id': 1, 'cancel': True})
            self.assertTrue(done.wait(3))
            yield json.dumps({'id': 2})

        def chunks(req, cancelled):
            yield b'\x11\x22'
            if req['id'] == 1:
                cancelled.wait(3)
                yield b'\x33\x44'

        serve(source(), emit, SimpleNamespace(chunks=chunks))
        self.assertEqual([msg['id'] for msg in messages], [1, 1, 2, 2])
        self.assertEqual([msg.get('seq') for msg in messages], [0, None, 0, None])
        self.assertEqual(messages[0]['pcm'], 'ESI=')
        self.assertTrue(messages[1]['done'])
        self.assertTrue(messages[3]['done'])

    def test_exception_detail_not_sent_to_client(self):
        def fail(*_):
            raise RuntimeError('private filename')

        result = []
        serve(['{"id":7}'], result.append, SimpleNamespace(chunks=fail))
        self.assertEqual(result[0]['id'], 7)
        self.assertNotIn('private filename', result[0]['error'])


@unittest.skipUnless(all(importlib.util.find_spec(m) for m in ('torch', 'numpy', 'soundfile')),
                     'Optional VoxCPM2 runtime dependencies absent')
class CpuRuntime(unittest.TestCase):
    def test_staged_weights_match_original(self):
        import torch
        nn = torch.nn

        class Model(nn.Module):
            def __init__(self):
                super().__init__()
                self.table = nn.Embedding(8, 8)
                self.layer = nn.Linear(8, 2)
                self.norm = nn.LayerNorm(2)

            def forward(self, x):
                return self.norm(self.layer(self.table(x)))

        config = SimpleNamespace(model_validate_json=lambda _: None)
        with torch.inference_mode():
            original = Model().bfloat16()
            state = original.state_dict()
            with staged_weights(torch, Model, config):
                copy = Model().bfloat16()
                self.assertTrue(copy.table.weight.is_meta)
                self.assertFalse(copy.norm.weight.is_meta)
                copy.load_state_dict(state, strict=False)
                for bad in (None, state['table.weight'].float()):
                    with self.assertRaises(VoiceError):
                        Model().bfloat16().load_state_dict({**state, 'table.weight': bad}, strict=False)
            self.assertFalse(Model().table.weight.is_meta)
            x = torch.tensor([1, 2, 4])
            self.assertTrue(torch.equal(original(x), copy(x)))

    def test_reference_cache_and_design_use_the_same_model(self):
        import torch
        encodes = []
        requests = []

        def encode(*, reference_wav_path):
            encodes.append(reference_wav_path)
            return {'ref_audio_feat': [0]}

        def generate(**options):
            requests.append(options)
            yield torch.tensor([[-2., 0., 2.]]), None, None

        voice = Synthesizer(SimpleNamespace(
            build_prompt_cache=encode, text_tokenizer=list, config=SimpleNamespace(max_length=1024),
            generate_with_prompt_cache_streaming=generate,
        ))
        with tempfile.TemporaryDirectory() as temp:
            path = str(Path(temp) / 'reference.wav')
            with wave.open(path, 'wb') as f:
                f.setparams((1, 2, 16000, 0, 'NONE', 'not compressed'))
                f.writeframes(bytes(32000))
            for mode in [{'path': path}, {'path': path}, {'prompt': 'Warm'}]:
                result = list(voice.chunks({'text': 'Hello.', **mode}, threading.Event()))
                self.assertEqual(result, [b'\x00\x80\x00\x00\xff\x7f'])
            self.assertEqual(encodes, [path])
            self.assertIs(requests[0]['prompt_cache'], requests[1]['prompt_cache'])
            self.assertIsNone(requests[2]['prompt_cache'])
            self.assertEqual(requests[2]['target_text'], '(Warm)Hello.')
            self.assertIsNone(voice.cache)


if __name__ == '__main__':
    unittest.main()
