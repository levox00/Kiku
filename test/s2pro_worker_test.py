"""Exercise the local S2-Pro adapter with tiny CPU tensors, no Fish checkout or weights."""
import importlib.util
from pathlib import Path
import sys
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch


@unittest.skipUnless(importlib.util.find_spec("torch"), "needs the local PyTorch environment")
class S2Worker(unittest.TestCase):
    def setUp(self):
        import torch
        self.torch = torch
        path = Path(__file__).resolve().parents[1] / "setup" / "s2pro_worker.py"
        spec = importlib.util.spec_from_file_location("s2pro_worker", path)
        worker = self.worker = importlib.util.module_from_spec(spec)
        deps = {
            "drama3_worker": SimpleNamespace(BF=torch.bfloat16, MIB=1024**2, VoiceError=ValueError,
                                              decoder=None, protocol=None),
            "psutil": Mock(), "safetensors.torch": Mock(),
            "fish_speech.models.text2semantic": Mock(), "fish_speech.tokenizer": Mock(),
        }
        with patch.dict(sys.modules, deps), patch.object(sys, "path", sys.path.copy()):
            spec.loader.exec_module(worker)
        worker.headroom = Mock()
        # Route only the adapter's allocations to CPU. Never touch CUDA or the global torch API.
        worker.torch = Mock(wraps=torch, int=torch.int, long=torch.long)
        for name in ("empty_like", "arange", "zeros", "tensor"):
            def cpu(*args, operation=getattr(torch, name), **kwargs):
                kwargs.pop("pin_memory", None)
                return operation(*args, **{**kwargs, "device": "cpu"})
            setattr(worker.torch, name, cpu)

    def test_two_layers_share_scratch_and_restore_their_own_weights_each_time(self):
        torch = self.torch
        scratch = torch.empty(4, dtype=torch.float16)
        layers = [torch.nn.Sequential(torch.nn.Linear(2, 2, bias=False)) for _ in range(2)]
        for index, layer in enumerate(layers):
            layer[0].weight.detach().fill_(index+1)
            self.worker.stage_layer(layer, scratch)
            self.assertEqual(layer[0].weight.data_ptr(), scratch.data_ptr())
        for index in (0, 1, 0):
            layers[index](torch.ones(1, 2, dtype=torch.float16))
            self.assertEqual(scratch.tolist(), [index+1]*4)

    def test_decode_uses_all_codebooks_and_rejects_bad_frames(self):
        worker, torch = self.worker, self.torch
        worker.prompt = Mock(return_value=torch.zeros(11, 23, dtype=torch.int))
        voice = worker.Voice.__new__(worker.Voice)
        voice.model = SimpleNamespace(layers=[], fast_layers=[], config=SimpleNamespace(codebook_size=4096))
        voice.temperature = voice.mass = voice.bias = None
        good = torch.tensor([worker.FIRST+1, *range(1, 11)]).view(11, 1)
        stop = torch.tensor([worker.EOS, *([0]*10)]).view(11, 1)
        decode = Mock(side_effect=[good, good, stop])
        worker.fish = SimpleNamespace(decode_one_token_ar=decode, RAS_WIN_SIZE=10)
        result = voice.codes("Ready.")
        self.assertEqual(tuple(result.shape), (1, 10, 2))
        self.assertEqual(result[0, :, 0].tolist(), list(range(1, 11)))
        self.assertEqual([call.kwargs["kv_len"] for call in decode.call_args_list], [23, 24, 25])
        bad = good.clone()
        bad[-1] = 4096
        decode.side_effect = [good, bad]
        with self.assertRaisesRegex(ValueError, "invalid audio codes"):
            voice.codes("Next.")
        decode.side_effect = [stop]
        with self.assertRaisesRegex(ValueError, "shorter sentence"):
            voice.codes("Next.")


if __name__ == "__main__":
    unittest.main()
