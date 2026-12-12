"""Local, single-speaker Nemotron ASR. stdin is 24 kHz mono s16le, stdout is JSONL."""
import argparse
from collections import deque
import json
import os
import re
import sys

# Keep the worker offline even when a local model directory is incomplete.
os.environ.update(HF_HUB_OFFLINE="1", TRANSFORMERS_OFFLINE="1", TOKENIZERS_PARALLELISM="false")
STEP = 20
FRAME = 320                        # 20 ms at 16 kHz
MAX_MS = 26_000
OPEN = re.compile(
    r"(?:\b(?:and|but|or|if|because|so|with|for|to|the|of|my|a|ich|und|oder|aber|wenn|weil|von|mit|"
    r"für|mein|meine|der|die|das|also|eigentlich|äh|um|uh|moment|wait|actually)|[,:\-…])\s*$", re.I)
REPAIR = re.compile(r"\b(?:actually,?\s+i mean|i mean|ich meine|sorry|ach nein|wait)\b", re.I)
WORD = re.compile(r"\b[^\W\d_]+\b")
# Streaming ASR often omits terminal punctuation. Limit early decisions
# to a short interrogative clause, with a verb and one final noun slot.
SHORT_QUESTION = re.compile(
    r"(?:(?:what|which|who|where|when|how)(?: \w+)? (?:is|are|was|were) "
    r"(?:my|your|our|their|his|her|the)|"
    r"(?:was|wer|wo|wann|wie|welche[rsn]?)(?: \w+)? (?:ist|sind|war|waren) "
    r"(?:(?:mein|dein|unser|ihr|sein)(?:e|er|en|es)?|der|die|das)) "
    r"(?!(?:new|old|other|first|last|best|next|favorite|favourite|only|most|"
    r"(?:neu|alt|ander|erst|letzt|best|nächst|einzig)(?:e|er|en|es)?)$)[^\W\d_]{3,}", re.I)


def private_text(text):
    """Suggest one repeated word after a correction. Never change the transcript."""
    repairs = list(REPAIR.finditer(text))
    if len(repairs) != 1:
        return text
    before = text[:repairs[0].start()]
    tail = text[repairs[0].end():]
    last = re.search(r"\b[^\W\d_]{2,}$", tail)
    if not last:
        return text
    prefix = last.group()
    words = {w for w in WORD.findall(before) if w.casefold().startswith(prefix.casefold())}
    if len(words) != 1:
        return text
    word = words.pop()
    if (not word.startswith(prefix) or len(word) <= len(prefix) or len(word) > len(prefix) * 2
            or (len(word) > 4 and len(prefix) < 3) or OPEN.search(word)):
        return text
    return text + word[len(prefix):]


def emit(**event):
    print(json.dumps(event, ensure_ascii=False), flush=True)


def decode(tokenizer, values):
    text = tokenizer.decode(values, skip_special_tokens=True)
    return " ".join(text.split())


class Turn:
    """Track only received audio. Proposals are private until the final event."""
    def __init__(self, item, start, tokenizer, send):
        self.item, self.start, self.tokenizer, self.send = item, start, tokenizer, send
        self.ids, self.text, self.offered = [], "", None
        self.longest = self.quiet = self.end_ms = self.clean = self.last_change = 0
        self.stale = False

    def event(self, kind, **fields):
        self.send(type=kind, item_id=self.item, audio_start_ms=self.start, **fields)

    def revoke(self):
        if self.offered:
            self.event("transcription.candidate_revoked", audio_end_ms=self.end_ms)
            self.offered = None

    def observe(self, through, active, clean):
        if active:
            self.revoke()
            if self.quiet >= 240:
                self.stale = True
            self.longest = max(self.longest, self.quiet)
            self.end_ms = through
            self.quiet = self.clean = 0
        elif self.end_ms:
            self.quiet += STEP
            self.clean = self.clean + STEP if clean else 0

    def put(self, tensor):
        self.ids.extend(tensor.detach().cpu().flatten().tolist())
        text = decode(self.tokenizer, self.ids)
        if text != self.text:
            if self.offered and not (text.startswith(self.text) and self.offered.startswith(text)):
                self.revoke()
            self.last_change = self.end_ms + self.quiet
            self.text = text
            self.stale = not text

    def end(self):
        pass

    def propose(self):
        if (self.quiet >= 80 and not self.offered and not self.stale and
                0 < self.end_ms - self.start <= 8000 and 0 < len(self.text) <= 500 and
                len(self.text.split()) >= 2 and not OPEN.search(self.text)):
            self.offered = private_text(self.text)
            self.event("transcription.candidate", audio_end_ms=self.end_ms, text=self.offered)

    def finished(self):
        # Generalization of the lab's turn rules. No subject names, topic-specific
        # completions or model trained on the laboratory recordings are bundled.
        if not self.text or OPEN.search(self.text) or len(REPAIR.findall(self.text)) > 1:
            return self.quiet >= 1340
        if self.stale or self.longest >= 720:
            return self.quiet >= 1100
        stable = self.end_ms + self.quiet - self.last_change >= 160
        if not stable or self.clean < self.quiet:
            return self.quiet >= 700
        # A previous mid-utterance pause or a recent revision is evidence
        # against interrupting, even if the current words look complete.
        if (self.longest < 240 and self.end_ms + self.quiet - self.last_change >= 220
                and self.offered == self.text and SHORT_QUESTION.fullmatch(self.text)):
            return self.quiet >= 540
        if self.text.endswith(("?", "!", ".")) or REPAIR.search(self.text):
            return self.quiet >= 520
        return self.quiet >= 800

    def complete(self, text):
        if self.offered != text:
            self.revoke()
        self.event("transcription.completed", audio_end_ms=self.end_ms, text=text)


def live_frames(pipe):
    """Stateful 2:3 resampler. Filtering survives Discord packet boundaries."""
    import numpy as np
    from scipy.signal import firwin, lfilter
    taps = (2 * firwin(61, 1 / 3)).astype(np.float32)
    state = np.zeros(len(taps) - 1, np.float32)
    up = np.zeros(960, np.float32)
    while True:
        buf = bytearray()
        while len(buf) < 960:
            part = pipe.read(960 - len(buf))
            if not part:
                return
            buf.extend(part)
        samples = np.frombuffer(buf, dtype="<i2").astype(np.float32) / 32768
        up[::2] = samples
        filtered, state = lfilter(taps, [1.0], up, zi=state)
        power = float(samples @ samples) / len(samples)
        yield filtered[::3].astype(np.float32), power > .008**2, power <= .004**2


def wav_frames(path):
    import math
    import numpy as np
    from scipy.signal import resample_poly
    import soundfile as sf
    with sf.SoundFile(path) as wav:
        if not (8000 <= wav.samplerate <= 192000 and 0 < len(wav) <= 120 * wav.samplerate
                and 0 < wav.channels <= 32):
            raise ValueError("Invalid benchmark WAV")
        divisor = math.gcd(16000, wav.samplerate)
        blocks = [b.mean(axis=1) for b in wav.blocks(blocksize=8192, dtype="float32", always_2d=True)]
        x = resample_poly(np.concatenate(blocks), 16000 // divisor, wav.samplerate // divisor)
    if not np.isfinite(x).all():
        raise ValueError("Invalid samples")
    for frame in np.pad(x, (0, 32000 + (-len(x) % FRAME))).reshape(-1, FRAME):
        power = float(frame @ frame) / FRAME
        yield frame, power > .008**2, power <= .004**2


def recognize(model, processor, lang, turn, source, preload):
    """Feed the transducer without restarting the encoder for every partial."""
    import numpy as np
    hop = processor.feature_extractor.hop_length
    half = processor.feature_extractor.n_fft // 2
    initial = processor.num_samples_first_audio_chunk
    size = processor.num_samples_per_audio_chunk
    audio = np.zeros((MAX_MS + 2000) * 16, np.float32)
    have = 0
    eof = stopped = False

    def append(block):
        nonlocal have
        t, (samples, active, clean) = block
        audio[have:have+FRAME] = samples
        have += FRAME
        turn.observe(t, active, clean)

    for block in preload:
        append(block)

    def arrive(end):
        nonlocal eof
        while have < end:
            block = next(source, None)
            if block is None:
                eof = True
                return
            append(block)

    def features(buf, first=False):
        batch = processor(buf, sampling_rate=16000, is_streaming=True,
                          is_first_audio_chunk=first, language=lang, return_tensors="pt")
        return batch.to(device=model.device, dtype=model.dtype)

    arrive(initial)
    if eof:
        return None
    first = features(audio[:initial], True)

    def chunks():
        nonlocal stopped
        offset = processor.num_mel_frames_first_audio_chunk
        yield first.input_features[:, :offset, :]
        while have < MAX_MS * 16:
            turn.propose()
            if turn.finished():
                stopped = True
                break
            start = offset * hop - half
            end = start + size
            arrive(end)
            if eof:
                return
            buf = audio[max(0, start):end]
            if start < 0:
                buf = np.pad(buf, (-start, 0))
            yield features(buf).input_features
            offset += processor.num_mel_frames_per_audio_chunk
        # One synthetic drain hop, after all real frames through the end decision.
        if stopped:
            yield features(np.zeros(size, np.float32)).input_features

    kwargs = dict(first)
    kwargs["input_features"] = chunks()
    result = model.generate(**kwargs, streamer=turn, return_dict_in_generate=True, max_new_tokens=512)
    if not stopped or eof:
        return None
    return decode(processor.tokenizer, result.sequences[0])


def process(model, processor, lang, frames, send):
    timeline = ((n * STEP, frame) for n, frame in enumerate(frames, 1))
    prefix = deque(maxlen=8)
    serial = 0
    for block in timeline:
        prefix.append(block)
        through, (_, active, _) = block
        if not active:
            continue
        serial += 1
        turn = Turn(str(serial), through - STEP, processor.tokenizer, send)
        turn.event("speech_started")
        text = recognize(model, processor, lang, turn, timeline, prefix)
        prefix.clear()
        if text is None:
            # Never promote a partial command on EOF, token limit or overlong audio.
            turn.revoke()
            quiet = 0
            for _, (_, active, _) in timeline:
                quiet = 0 if active else quiet + STEP
                if quiet >= 1100:
                    break
            continue
        turn.complete(text)


def runtime():
    import torch
    import librosa
    import scipy.signal
    import soundfile
    from transformers import AutoModelForRNNT, AutoProcessor
    from transformers.models.nemotron3_5_asr import Nemotron3_5AsrProcessor
    return torch, AutoModelForRNNT, AutoProcessor


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--model")
    parser.add_argument("--language", choices=["en", "de", "auto"], default="en")
    parser.add_argument("--device", choices=["auto", "cuda", "cpu"], default="auto")
    parser.add_argument("--wav")
    args = parser.parse_args()
    torch, auto_model, auto_processor = runtime()
    if args.check:
        return
    if not args.model:
        parser.error("--model is required")
    torch.set_num_threads(4)
    cuda = args.device != "cpu" and torch.cuda.is_available() and torch.cuda.is_bf16_supported()
    if cuda and torch.cuda.mem_get_info()[0] < 2350 * 2**20:
        cuda = False
    if args.device == "cuda" and not cuda:
        raise RuntimeError("CUDA BF16 or GPU memory unavailable")
    device = "cuda" if cuda else "cpu"
    dtype = torch.bfloat16 if cuda else torch.float32
    lang = {"en":"en-US", "de":"de-DE", "auto":"auto"}[args.language]
    processor = auto_processor.from_pretrained(args.model, local_files_only=True)
    processor.set_num_lookahead_tokens(0 if cuda else 3)
    model = auto_model.from_pretrained(args.model, local_files_only=True, dtype=dtype).eval().to(device)
    with torch.inference_mode():
        if args.wav:
            sentences = []

            def collect(**event):
                if event["type"] == "transcription.completed" and event["text"]:
                    sentences.append(event["text"])

            process(model, processor, lang, wav_frames(args.wav), collect)
            emit(text=" ".join(sentences))
        else:
            emit(type="ready", device=device)
            process(model, processor, lang, live_frames(sys.stdin.buffer), emit)


if __name__ == "__main__":
    try:
        main()
    except Exception:
        emit(type="error", error="Nemotron ASR failed. Verify the runtime, device and complete model files.")
        raise
