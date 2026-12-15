"""Local Parakeet ASR. One weights copy, separate segmented 24 kHz input streams."""
import argparse
import collections
import hashlib
import json
import os
from pathlib import Path
import struct
import sys
import tarfile

os.environ["HF_HUB_OFFLINE"] = "1"
os.environ["HF_HUB_DISABLE_PROGRESS_BARS"] = "1"
os.environ["TRANSFORMERS_VERBOSITY"] = "error"

import numpy as np
from scipy.signal import resample_poly
import soundfile as sf
from tokenizers import Tokenizer
import torch
from transformers import (ParakeetForTDT, ParakeetForRNNT, ParakeetFeatureExtractor,
                          NemotronAsrStreamingConfig, NemotronAsrStreamingForRNNT,
                          NemotronAsrStreamingFeatureExtractor)

MULTI = "asr-multitalker-parakeet"
ULTRA = "asr-parakeet-ultra"
RNNT = "asr-parakeet-rnnt-1.1b"
NEMO_SHA = "afaefe89829e201a0ee22c67a715eb5a467bd06c0704cc1579fbfb370fb5be73"


def tensor_name(key):
    # NeMo FastConformer -> Transformers causal streaming encoder.
    for src, dst in {
        "encoder.pre_encode.conv.0.": "encoder.subsampling.conv_in.",
        "encoder.pre_encode.conv.2.": "encoder.subsampling.layers.0.depthwise_conv.",
        "encoder.pre_encode.conv.3.": "encoder.subsampling.layers.0.pointwise_conv.",
        "encoder.pre_encode.conv.5.": "encoder.subsampling.layers.1.depthwise_conv.",
        "encoder.pre_encode.conv.6.": "encoder.subsampling.layers.1.pointwise_conv.",
        "encoder.pre_encode.out.": "encoder.subsampling.linear.",
        "decoder.prediction.embed.": "decoder.embedding.",
        "decoder.prediction.dec_rnn.lstm.": "decoder.lstm.",
        "joint.pred.": "decoder.decoder_projector.",
        "joint.enc.": "encoder_projector.",
        "joint.joint_net.2.": "joint.head.",
        ".batch_norm.": ".norm.",
        ".pos_bias_": ".bias_",
        ".linear_q.": ".q_proj.",
        ".linear_k.": ".k_proj.",
        ".linear_v.": ".v_proj.",
        ".linear_out.": ".o_proj.",
        ".linear_pos.": ".relative_k_proj.",
    }.items():
        key = key.replace(src, dst)
    return key


def multitalker(folder):
    # Only the pinned checkpoint is accepted. Never extract files into the
    # installation, evaluate YAML targets or load Python modules from an archive.
    path = folder / "multitalker-parakeet-streaming-0.6b-v1.nemo"
    with path.open("rb") as source:
        if hashlib.file_digest(source, "sha256").hexdigest() != NEMO_SHA:
            raise ValueError("Invalid Multitalker checkpoint")
        source.seek(0)
        with tarfile.open(fileobj=source, mode="r:") as archive:
            vocab = next(m for m in archive if m.name.endswith("_tokenizer.vocab"))
            pieces = [line.split("\t")[0] for line in archive.extractfile(vocab).read().decode().splitlines()]
            weights = torch.load(archive.extractfile("model_weights.ckpt"), map_location="cpu", weights_only=True)
    if len(pieces) != 1024:
        raise ValueError("Wrong Multitalker vocabulary")
    config = NemotronAsrStreamingConfig(encoder_config=dict(
        num_mel_bins=128, attention_bias=False, convolution_bias=False, scale_input=False,
        sliding_window=71, default_num_lookahead_tokens=13))
    model = NemotronAsrStreamingForRNNT(config)
    state = {tensor_name(k): v for k, v in weights.items()
             if not k.startswith(("preprocessor.", "spk_kernels.", "bg_spk_kernels."))}
    model.load_state_dict(state, strict=True, assign=True)

    def kernel(prefix):
        layers = torch.nn.Sequential(torch.nn.Linear(1024, 1024), torch.nn.ReLU(),
                                     torch.nn.Identity(), torch.nn.Linear(1024, 1024))
        layers.load_state_dict({k[len(prefix):]: v for k, v in weights.items() if k.startswith(prefix)})
        return layers

    # Discord supplies already isolated participants. NeMo single-speaker
    # mode uses foreground=1 and background=0 before the first encoder layer.
    model.foreground = kernel("spk_kernels.0.")
    model.background = kernel("bg_spk_kernels.0.")

    def inject(layer, inputs):
        x = inputs[0]
        return (x + model.foreground(x) + model.background(torch.zeros_like(x)), *inputs[1:])

    model.encoder.layers[0].register_forward_pre_hook(inject)
    extractor = NemotronAsrStreamingFeatureExtractor(feature_size=128)

    def decode(ids):
        return "".join(pieces[i] for i in ids if 0 < i < 1024).replace("▁", " ").strip()
    return model, extractor, decode


class Recognizer:
    def __init__(self, path, device):
        torch.set_num_threads(min(6, os.cpu_count() or 2))
        if device == "auto":
            device = "cuda" if torch.cuda.is_available() else "cpu"
        self.device = device
        self.dtype = torch.float32
        if device == "cuda":
            self.dtype = torch.bfloat16 if torch.cuda.is_bf16_supported() else torch.float16
        self.multi = path.name == MULTI
        self.options = {}
        if self.multi:
            model, self.features, self.decode = multitalker(path)
        elif path.name in (ULTRA, RNNT):
            ultra = path.name == ULTRA
            cls = ParakeetForTDT if ultra else ParakeetForRNNT
            model, info = cls.from_pretrained(str(path), local_files_only=True, dtype=self.dtype,
                                              output_loading_info=True)
            # Kiku delimits utterances at the microphone, so Ultra's optional
            # long-recording VAD head is not used.
            if (info["missing_keys"] or info["mismatched_keys"] or info["error_msgs"] or
                    any(not k.startswith("vad_head.") for k in info["unexpected_keys"])):
                raise ValueError("Incompatible Parakeet checkpoint")
            self.features = ParakeetFeatureExtractor(feature_size=128 if ultra else 80)
            tok = Tokenizer.from_file(str(path / "tokenizer.json"))
            blank = model.config.blank_token_id
            self.decode = lambda ids: tok.decode([i for i in ids if i < blank]).strip()
            if ultra:
                # The TDT joint head also predicts five durations. Never feed
                # those indices into the decoder vocabulary.
                self.options.update(suppress_tokens=list(range(8193, 8198)), eos_token_id=3)
        else:
            raise ValueError("Unknown Parakeet model")
        self.model = model.to(device=device, dtype=self.dtype).eval()
        self.model.decoder.lstm.flatten_parameters()
        self.options["decoder_start_token_id"] = model.config.blank_token_id

    @torch.inference_mode()
    def transcribe(self, audio):
        data = self.features(audio, sampling_rate=16000, return_tensors="pt").to(self.device, dtype=self.dtype)
        result = self.model.generate(**data, **self.options)
        return self.decode(result.sequences[0].tolist())


def send(**event):
    print(json.dumps(event, ensure_ascii=True), flush=True)


class Stream:
    # Each input packet is 24 kHz signed 16-bit mono. Count time in 20 ms frames.
    def __init__(self, number, recognizer):
        self.number = number
        self.recognizer = recognizer
        self.preroll = collections.deque(maxlen=10)
        self.audio = []
        self.pending = b""
        self.index = self.silence = self.voiced = self.start = 0

    def event(self, kind, **data):
        send(stream=self.number, type=kind, item_id=str(self.start), audio_start_ms=self.start * 20, **data)

    def text(self):
        samples = np.frombuffer(b"".join(self.audio), dtype="<i2").astype(np.float32) / 32768
        return self.recognizer.transcribe(resample_poly(samples, 2, 3))

    def push(self, data):
        data = self.pending + data
        limit = len(data) // 960 * 960
        self.pending = data[limit:]
        for offset in range(0, limit, 960):
            frame = data[offset:offset+960]
            self.index += 1
            samples = np.frombuffer(frame, dtype="<i2").astype(np.float32)
            voiced = np.mean(samples * samples) >= (32768 * .008) ** 2
            if not self.audio:
                self.preroll.append(frame)
                self.voiced = self.voiced + 1 if voiced else 0
                if self.voiced < 3:
                    continue
                self.audio = list(self.preroll)
                self.preroll.clear()
                self.start = self.index - len(self.audio)
                self.event("speech_started")
                continue
            self.audio.append(frame)
            self.voiced += int(voiced)
            self.silence = 0 if voiced else self.silence + 1
            if self.silence >= 23 or len(self.audio) >= 1000:
                end = (self.index - self.silence) * 20
                self.event("speech_stopped", audio_end_ms=end)
                text = self.text() if self.voiced >= 7 else ""
                self.event("transcription.completed", audio_end_ms=end, text=text)
                self.audio.clear()
                self.voiced = self.silence = 0
            elif self.recognizer.multi and len(self.audio) % 56 == 0 and not self.silence:
                # Refresh a bounded partial hypothesis. Never commit partial
                # words to dialogue, memory or another participant's stream.
                self.event("transcription.partial", text=self.text())


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--model", type=Path)
    parser.add_argument("--device", choices=["auto", "cpu", "cuda"], default="auto")
    parser.add_argument("--wav", type=Path)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    if args.check:
        return
    recognizer = Recognizer(args.model, args.device)
    if args.wav:
        audio, rate = sf.read(args.wav, dtype="float32")
        if rate != 16000 or audio.ndim != 1 or len(audio) > 120 * rate:
            raise ValueError("Expected 16 kHz mono input up to 120 seconds")
        send(text=" ".join(recognizer.transcribe(audio[i:i+20*rate])
                           for i in range(0, len(audio), 20*rate)))
        return
    # Pay the initial device and feature extraction cost before accepting a call.
    recognizer.transcribe(np.zeros(16000, dtype=np.float32))
    streams = {}
    send(type="ready", device=recognizer.device)
    while header := sys.stdin.buffer.read(8):
        number, length = struct.unpack("<II", header)
        if length == 0:
            streams.pop(number, None)
            continue
        if length > 48000 or length % 2 or (number not in streams and len(streams) >= 8):
            raise ValueError("Invalid stream frame")
        data = sys.stdin.buffer.read(length)
        if len(data) != length:
            return
        if number not in streams:
            streams[number] = Stream(number, recognizer)
        streams[number].push(data)


if __name__ == "__main__":
    main()
