"""One local Drama 3 worker. Read only the FP8 experts selected by Fish's router.

The separately installed Fish Speech runtime owns generation, sampling and DAC
decoding. This adapter targets the exact checkpoint layout pinned in Kiku.
"""
import base64
import collections
import concurrent.futures
import gc
import json
import os
from pathlib import Path
import struct
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from drama3_storage import ExpertReader, prepare

# Reserve stdout for one JSON reply per request, including during third-party imports.
protocol = sys.stdout
sys.stdout = sys.stderr
os.environ["FISH_DRAMA3_CUDA_GRAPH"] = "0"  # Disk reads cannot be captured.
import numpy as np
import psutil
import torch
from torch import nn
from torch.overrides import TorchFunctionMode
from safetensors import safe_open
from tokenizers import Tokenizer
from fish_speech.models.text2semantic.fish_omni.model import (
    AUDIO_DECODER_PREFIXES, FishOmniAudioDecoder, FishOmniBackbone, FishOmniConfig,
    FishOmniModel, load_audio_decoder_weights, load_backbone_weights,
)
from fish_speech.models.text2semantic.fish_omni.generate import build_drama3_prompt, generate_drama3
from fish_speech.models.text2semantic.fish_omni.fp8_moe import fp8_gemm_supported, fp8_moe_forward
from fish_speech.models.text2semantic.inference import load_codec_model

MIB = 1024**2
BF = torch.bfloat16
FRAME_LIMIT = 256
SHARDS = [f"model-{i:05d}-of-00015.safetensors" for i in range(1, 16)]


class VoiceError(Exception):
    """Only these messages may be sent to Studio."""


def headroom(start=False):
    if torch.cuda.mem_get_info()[0] < (9216 if start else 1152) * MIB:
        raise VoiceError("Drama 3 needs about 9 GiB free VRAM before loading. Unload other models first.")
    if psutil.virtual_memory().available < (10240 if start else 3584) * MIB:
        raise VoiceError("Drama 3 needs more system memory. Free at least 10 GiB before loading.")


def read_layout(root):
    locations = {}
    scales = np.empty((40, 256, 192), dtype=np.float32)
    for name in SHARDS:
        path = root / name
        with path.open("rb") as file:
            length, = struct.unpack("<Q", file.read(8))
            if length > 16 * MIB:
                raise VoiceError("Invalid Drama 3 shard header.")
            header = json.loads(file.read(length))
            base = 8 + length
            for key, meta in header.items():
                if ".experts." not in key or not key.endswith(".down_proj.weight"):
                    continue
                layer = int(key.split(".layers.")[1].split(".")[0])
                expert = int(key.split(".experts.")[1].split(".")[0])
                pos = meta["data_offsets"][0]
                scale = header[key + "_scale_inv"]["data_offsets"][0]
                for i, projection in enumerate(("down", "gate", "up")):
                    part = key.replace("down_proj", projection + "_proj")
                    w = header[part]
                    s = header[part + "_scale_inv"]
                    if (w["dtype"] != "F8_E4M3" or s["dtype"] != "F32" or
                            w["data_offsets"] != [pos + i*MIB, pos + (i+1)*MIB] or
                            s["data_offsets"] != [scale + i*256, scale + (i+1)*256]):
                        raise VoiceError("The Drama 3 files do not match Kiku's pinned revision.")
                file.seek(base + scale)
                if file.readinto(scales[layer, expert]) != 768:
                    raise VoiceError("Incomplete Drama 3 scales.")
                locations[layer, expert] = (path, base + pos)
    if len(locations) != 40 * 256:
        raise VoiceError("Incomplete Drama 3 expert table.")
    return locations, torch.from_numpy(scales)


class ExpertBank:
    """A single GPU layer shared by all 40 blocks and a bounded host LRU."""

    def __init__(self, root, stripes=()):
        self.locations, scales = read_layout(root)
        self.reader = ExpertReader(self.locations, stripes)
        self.down_scales = scales[:, :, :64].reshape(40, 256, 16, 4).contiguous().cuda()
        self.pair_scales = scales[:, :, 64:].reshape(40, 256, 8, 16).contiguous().cuda()
        self.down = torch.empty((256, 2048, 512), dtype=torch.float8_e4m3fn, device="cuda")
        self.pair = torch.empty((256, 1024, 2048), dtype=torch.float8_e4m3fn, device="cuda")
        self.raw_down = self.down.view(torch.uint8).flatten(1)
        self.raw_pair = self.pair.view(torch.uint8).flatten(1)
        self.pool = concurrent.futures.ThreadPoolExecutor(max_workers=8 * self.reader.drives)
        self.rows = collections.OrderedDict()
        self.last_check = 0

    def read(self, key, row):
        self.reader.primary(key, memoryview(row.numpy()))

    def stage(self, layer, ids):
        # The preceding layer's copies have completed at indices.tolist().
        # Wait between batches of a longer prefill before recycling pinned rows.
        for start in range(0, len(ids), 16):
            if start:
                torch.cuda.current_stream().synchronize()
            batch = []
            for expert in ids[start:start+16]:
                key = (layer, expert)
                row = self.rows.pop(key, None)
                pending = ()
                if row is None:
                    if len(self.rows) >= self.limit:
                        _, row = self.rows.popitem(last=False)
                    else:
                        row = torch.empty(3 * MIB, dtype=torch.uint8, pin_memory=True)
                    if self.reader.drives == 1:
                        pending = (self.pool.submit(self.read, key, row),)
                    else:
                        pending = self.reader.submit(self.pool, key, memoryview(row.numpy()))
                self.rows[key] = row
                batch.append((expert, row, pending))
            for expert, row, pending in batch:
                for job in pending:
                    job.result()
                self.raw_down[expert].copy_(row[:MIB], non_blocking=True)
                self.raw_pair[expert].copy_(row[MIB:], non_blocking=True)

    def evaluate(self, layer, hidden, indices, weights):
        if time.monotonic() - self.last_check > .5:
            headroom()
            self.last_check = time.monotonic()
        ids = sorted(set(indices.flatten().tolist()))
        self.stage(layer, ids)
        return fp8_moe_forward(hidden, indices, weights, self.pair, self.pair_scales[layer],
                               self.down, self.down_scales[layer])


class Experts(nn.Module):
    def __init__(self, layer, bank):
        super().__init__()
        self.layer = layer
        self.bank = bank

    def forward(self, hidden, indices, weights):
        return self.bank.evaluate(self.layer, hidden, indices, weights)


class HostEmbedding(nn.Module):
    def __init__(self, root):
        super().__init__()
        with safe_open(str(root / SHARDS[0]), framework="pt", device="cpu") as file:
            self.weight = file.get_tensor("model.language_model.embed_tokens.weight")

    def forward(self, ids):
        return nn.functional.embedding(ids, self.weight).cuda()


def parameters(root, audio):
    for name in SHARDS:
        headroom()
        with safe_open(str(root / name), framework="pt", device="cpu") as file:
            for key in file.keys():
                if key.startswith(AUDIO_DECODER_PREFIXES) != audio:
                    continue
                if not audio and (".experts." in key or key.endswith("embed_tokens.weight")):
                    continue
                yield key, file.get_tensor(key)


class CompactMaskInit(TorchFunctionMode):
    # The pinned windowed DAC constructs the actual mask at sequence length
    # during forward. Skip allocating its unused square fallback during init.
    def __torch_function__(self, func, types, args=(), kwargs=None):
        kwargs = kwargs or {}
        if func is torch.ones and args == (32768, 32768) and kwargs.get("dtype") == torch.bool:
            return torch.ones(1, 1, dtype=torch.bool)
        return func(*args, **kwargs)


def decoder(root, codec_path=None):
    with CompactMaskInit():
        codec = load_codec_model(codec_path or root / "codec.pth", "cpu", BF)
    del codec.encoder, codec.quantizer.pre_module, codec.quantizer.downsample
    for module in codec.modules():
        if hasattr(module, "causal_mask"):
            if (type(module).__name__ != "WindowLimitedTransformer" or not module.causal
                    or module.use_kv_cache or module.causal_mask.numel() != 1):
                raise VoiceError("Incompatible Fish Speech codec. Check the revision in VOICE-MODELS.md.")
            if module.freqs_cis is not None:
                module.freqs_cis = module.freqs_cis[:4096].clone()
    gc.collect()
    return codec.cuda().eval()


class Voice:
    def __init__(self, root, stripes=()):
        headroom(start=True)
        config = FishOmniConfig.from_dict(json.loads((root / "config.json").read_text(encoding="utf-8")))
        tokenizer = Tokenizer.from_file(str(root / "tokenizer.json"))
        if not config.fp8_experts or config.text.num_hidden_layers != 40:
            raise VoiceError("The selected model is not the 40-layer FP8 Drama 3 checkpoint.")
        bank = ExpertBank(root, stripes) if stripes else ExpertBank(root)
        self.reader = getattr(bank, "reader", None)
        with torch.device("meta"):
            backbone = FishOmniBackbone(config.text, fp8_experts=True, dtype=BF)
            backbone.model.embed_tokens = nn.Identity()
            for index, layer in enumerate(backbone.model.layers):
                layer.mlp.experts = Experts(index, bank)
            tower = FishOmniAudioDecoder(config, dtype=BF)
        backbone.to_empty(device="cuda")
        load_backbone_weights(backbone, parameters(root, False))
        backbone.model.embed_tokens = HostEmbedding(root)
        tower.to_empty(device="cuda")
        load_audio_decoder_weights(tower, parameters(root, True))
        self.model = FishOmniModel(config, backbone, tower, tokenizer).eval()
        self.codec = decoder(root)
        self.decoder_warm = False
        # Keep at most 4.5 GiB of pinned rows and leave 6 GiB for other apps.
        bank.limit = max(16, min(1536, (psutil.virtual_memory().available // MIB - 6144) // 3))
        headroom()

    def synthesize(self, text):
        prompt = build_drama3_prompt(text, self.model.tokenizer, self.model.config)
        if len(prompt) > 256:
            raise VoiceError("Drama 3 needs a shorter prompt.")
        codes, finish = generate_drama3(self.model, prompt, max_new_tokens=FRAME_LIMIT,
                                        temperature=1., top_k=30, top_p=.9, epsilon_cutoff=0.)
        if finish != "eos" or not len(codes):
            raise VoiceError("Drama 3 could not finish this clip. Try one shorter sentence.")
        indices = codes[:, 1:].T.contiguous().unsqueeze(0).cuda()
        # The very first DAC pass can differ from subsequent BF16 decodes.
        # Warm it once with an independent copy before returning any samples.
        if not self.decoder_warm:
            self.codec.from_indices(indices.clone())
            self.decoder_warm = True
        samples = self.codec.from_indices(indices)[0, 0].float().cpu().numpy()
        if len(samples) != len(codes) * 2048 or not np.isfinite(samples).all():
            raise VoiceError("Invalid Drama 3 audio.")
        pcm = np.floor(samples * 32768).clip(-32768, 32767).astype("<i2")
        return base64.b64encode(pcm).decode("ascii")


@torch.inference_mode()
def main():
    torch.set_num_threads(4)
    if sys.argv[1] == "--prepare-ssd":
        locations, _ = read_layout(Path(sys.argv[2]))
        print(json.dumps(prepare(locations, sys.argv[3:])), file=protocol, flush=True)
        return
    if not torch.cuda.is_available() or not fp8_gemm_supported([torch.device("cuda", 0)]):
        raise VoiceError("Drama 3 needs CUDA, Triton and a GPU with FP8 support (SM 8.9 or newer).")
    if sys.argv[1] == "--check":
        print("Fish Speech and CUDA FP8 available.")
        return
    root = Path(sys.argv[1])
    voice = None
    for line in sys.stdin:
        reply = {}
        try:
            request = json.loads(line)
            reply["id"] = request["id"]
            text = request["text"].strip()
            if not text or len(text) > 400:
                raise VoiceError("Use a short sentence of 1 to 400 characters for Drama 3.")
            if voice is None:
                voice = Voice(root, sys.argv[2:])
            reply.update(pcm=voice.synthesize(text), rate=44100, device="cuda",
                         ssdDrives=voice.reader.drives if voice.reader else 1)
        except VoiceError as error:
            reply["error"] = str(error)
        except Exception as error:
            print(type(error).__name__, file=sys.stderr)
            reply["error"] = "Drama 3 failed. Check the pinned Fish Speech runtime, model files and GPU memory."
        print(json.dumps(reply), file=protocol, flush=True)
        if "error" in reply:
            break


if __name__ == "__main__":
    main()
