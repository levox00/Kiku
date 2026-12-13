"""Kiku's local S2-Pro adapter. FP16 generation, BF16 Fish DAC, no provider API."""
import base64
import gc
import json
from pathlib import Path
import sys

# The worker is launched with -P. Import only the sibling adapter from Kiku.
# It redirects third-party output to stderr and keeps the original wire stream.
sys.path.insert(0, str(Path(__file__).resolve().parent))
from drama3_worker import BF, MIB, VoiceError, decoder, protocol

import numpy as np
import psutil
import torch
from torch import nn
from torch.nn.attention import sdpa_kernel, SDPBackend
from safetensors.torch import load_file
from fish_speech.models.text2semantic import llama, inference as fish
from fish_speech.tokenizer import FishTokenizer

FP16 = torch.float16
EOS = 151645
FIRST, LAST = 151678, 155773
CONTEXT = 512
FRAME_LIMIT = 256
HOST_LAYERS = 15
LAYER_WORDS = 100930816


def headroom(start=False):
    if torch.cuda.mem_get_info()[0] < (8192 if start else 1024) * MIB:
        raise VoiceError("S2-Pro needs 8 GiB free VRAM before loading. Unload other models first.")
    if psutil.virtual_memory().available < (10240 if start else 3584) * MIB:
        raise VoiceError("S2-Pro needs 10 GiB free system memory before loading.")


def stage_layer(layer, scratch):
    # Each pre-hook is retained by its own block. The current CUDA stream
    # completes that block before the next hook can overwrite the scratch area.
    host = torch.empty_like(scratch, device="cpu", pin_memory=True)
    offset = 0
    for key, parameter in list(layer.named_parameters()):
        end = offset + parameter.numel()
        host[offset:end].copy_(parameter.detach().reshape(-1))
        shared = scratch[offset:end].view_as(parameter)
        parent, name = key.rsplit(".", 1)
        setattr(layer.get_submodule(parent), name, nn.Parameter(shared, requires_grad=False))
        offset = end
    if offset != scratch.numel():
        raise VoiceError("Incompatible S2-Pro layer layout.")

    def restore(_module, _inputs):
        scratch.copy_(host, non_blocking=True)

    layer.register_forward_pre_hook(restore)


def load_model(root):
    config = llama.BaseModelArgs.from_pretrained(str(root))
    config.max_seq_len = CONTEXT
    tokenizer = FishTokenizer.from_pretrained(root)
    if not (config.n_layer == 36 and config.n_fast_layer == 4 and config.num_codebooks == 10
            and config.tie_word_embeddings and config.semantic_begin_id == tokenizer.semantic_begin_id == FIRST
            and config.semantic_end_id == tokenizer.semantic_end_id == LAST
            and tokenizer.get_token_id(fish.IM_END_TOKEN) == EOS):
        raise VoiceError("The selected files do not match Kiku's S2-Pro checkpoint.")
    with torch.device("meta"):
        model = llama.DualARTransformer(config)
    model.tokenizer = tokenizer
    model.freqs_cis = llama.precompute_freqs_cis(CONTEXT, config.head_dim, config.rope_base)
    model.fast_freqs_cis = llama.precompute_freqs_cis(config.num_codebooks, config.fast_head_dim, config.rope_base)
    model.causal_mask = torch.ones(CONTEXT, CONTEXT, dtype=torch.bool).tril_()
    weights = {}
    for i in (1, 2):
        weights.update(load_file(root / f"model-{i:05d}-of-00002.safetensors", device="cpu"))
    if sum(w.numel() for w in weights.values()) != 4561852416 or any(w.dtype != BF for w in weights.values()):
        raise VoiceError("Incompatible S2-Pro weights. Verify the pinned download.")
    model.load_state_dict(llama._remap_fish_qwen3_omni_keys(weights), strict=True, assign=True)
    del weights
    # Move the fast network and embeddings once. Avoid a full GPU copy even
    # at startup. The remaining 21 text layers also reside on the device.
    layers = model.layers
    model.layers = nn.ModuleList()
    model.to(device="cuda", dtype=FP16)
    model.layers = layers
    scratch = torch.empty(LAYER_WORDS, device="cuda", dtype=FP16)
    for i, block in enumerate(layers):
        headroom()
        if i < HOST_LAYERS:
            stage_layer(block, scratch)
        else:
            block.to(device="cuda", dtype=FP16)
    with torch.device("cuda"):
        model.setup_caches(1, CONTEXT, FP16)
    model._cache_setup_done = True
    return model.eval()


def prompt(model, text):
    conversation = fish.Conversation()
    for role, value in (("system", "convert the provided text to speech"), ("user", text), ("assistant", "")):
        last = role == "assistant"
        parts = [] if last else [fish.TextPart(text=value, cal_loss=False)]
        conversation.append(fish.Message(role=role, parts=parts, cal_loss=False, add_im_start=True,
                                         add_im_end=not last, **({"modality": "voice"} if last else {})))
    tokens, _, _ = conversation.encode_for_inference(model.tokenizer, num_codebooks=10)
    if tokens.shape[0] != 11 or tokens.size(1) + FRAME_LIMIT > CONTEXT:
        raise VoiceError("S2-Pro needs a shorter prompt.")
    return tokens.cuda()


class Voice:
    def __init__(self, root, codec_path=None):
        headroom(start=True)
        self.codec = decoder(root, codec_path)
        self.model = load_model(root)
        self.temperature = torch.tensor(1., device="cuda", dtype=FP16)
        self.mass = torch.tensor(.9, device="cuda", dtype=FP16)
        self.bias = torch.full((1, 1, self.model.config.vocab_size), -torch.inf, device="cuda", dtype=FP16)
        self.bias[:, :, FIRST:LAST+1] = 0
        self.bias[:, :, EOS] = 0
        self.warmed = False
        gc.collect()
        torch.cuda.empty_cache()
        headroom()

    def codes(self, text):
        model = self.model
        for layer in (*model.layers, *model.fast_layers):
            cache = layer.attention.kv_cache
            cache.k_cache.zero_()
            cache.v_cache.zero_()
        tokens = prompt(model, text)
        size = tokens.size(1)
        history = torch.zeros((11, fish.RAS_WIN_SIZE), device="cuda", dtype=torch.int)
        position = torch.tensor([size], device="cuda", dtype=torch.int)
        frame = fish.decode_one_token_ar(model, tokens[None], torch.arange(size, device="cuda"),
                                         self.temperature, self.mass, 30, self.bias, None, None, kv_len=size)
        output = []
        for step in range(FRAME_LIMIT):
            if step:
                # Match the FP16 host benchmark's dynamic attention length.
                with sdpa_kernel(SDPBackend.MATH):
                    frame = fish.decode_one_token_ar(
                        model, frame.reshape(1, 11, 1).int(), position, self.temperature, self.mass,
                        30, self.bias, None, None, previous_tokens=history, kv_len=size+step)
                position.add_(1)
                history = history.roll(-1, dims=1)
                history[:, -1] = frame.view(11)
            ids = frame.view(-1).tolist()
            if ids[0] == EOS:
                if output:
                    return torch.tensor(output, device="cuda", dtype=torch.long).T.contiguous().unsqueeze(0)
                break
            if (len(ids) != 11 or ids[0] != FIRST + ids[1] or not FIRST <= ids[0] <= LAST
                    or min(ids[2:]) < 0 or max(ids[2:]) >= model.config.codebook_size):
                raise VoiceError("S2-Pro returned invalid audio codes.")
            output.append(ids[1:])
            if step % 4 == 0:
                headroom()
        raise VoiceError("S2-Pro could not finish this clip. Try one shorter sentence.")

    def synthesize(self, text):
        indices = self.codes(text)
        if not self.warmed:
            self.codec.from_indices(indices.clone())
            self.warmed = True
        samples = self.codec.from_indices(indices)[0, 0].float().cpu().numpy()
        if len(samples) != indices.size(-1) * 2048 or not np.isfinite(samples).all():
            raise VoiceError("Invalid S2-Pro audio.")
        pcm = np.floor(samples * 32768).clip(-32768, 32767).astype("<i2")
        return base64.b64encode(pcm).decode("ascii")


@torch.inference_mode()
def main():
    torch.set_num_threads(4)
    if not torch.cuda.is_available() or not torch.cuda.is_bf16_supported():
        raise VoiceError("S2-Pro needs CUDA with BF16 support for the Fish codec.")
    if sys.argv[1] == "--check":
        if not callable(getattr(llama, "_remap_fish_qwen3_omni_keys", None)) or not hasattr(fish, "decode_one_token_ar"):
            raise VoiceError("Use the pinned Fish Speech revision from VOICE-MODELS.md.")
        print("Fish Speech and S2-Pro CUDA available.")
        return
    root = Path(sys.argv[1])
    codec_path = Path(sys.argv[2]) if len(sys.argv) > 2 else None
    voice = None
    for line in sys.stdin:
        reply = {}
        try:
            request = json.loads(line)
            reply["id"] = request["id"]
            text = request["text"].strip()
            if not text or len(text) > 400:
                raise VoiceError("Use a short sentence of 1 to 400 characters for S2-Pro.")
            if voice is None:
                voice = Voice(root, codec_path)
            reply.update(pcm=voice.synthesize(text), rate=44100, device="cuda")
        except VoiceError as error:
            reply["error"] = str(error)
        except Exception as error:
            print(type(error).__name__, file=sys.stderr)
            reply["error"] = "S2-Pro failed. Check the pinned Fish Speech runtime, model files and GPU memory."
        print(json.dumps(reply), file=protocol, flush=True)
        if "error" in reply:
            break


if __name__ == "__main__":
    main()
