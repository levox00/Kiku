"""Shared feature hashing and word tokenization. No downloads or private inputs."""
import re
from zlib import crc32

BINS = 8192
LIMIT = 112


def words(text):
    return re.findall(r"@\w+|[\w']+|[^\w\s]", text, flags=re.U)


def features(text):
    text = text.lower().replace("ß", "ss")
    # New player names and poll options should not change the intent.
    # Preserve the original utterance for literal argument copying in convo.py.
    if re.search(r"\b(?:umfrage|abstimmung|voting)\b", text):
        text = re.sub(r"(:|zwischen|mit)\s+[\w '+-]{1,40}\s+(oder|und)\s+[\w '+-]{1,40}[.!?]*$", r"\1 option \2 option", text)
    text = re.sub(r"\b(spitznamen zu|nickname auf|nenn mich ab jetzt|ich heisse|ich spiele gerade|ich zocke gerade)\s+[\w '+-]{1,40}[.!?]*$",r"\1 platzhalter",text)
    tokens = re.findall(r"[\w']+", text)[:48]
    # Put words and bigrams first, then subwords to tolerate ASR and inflection.
    parts = tokens * 2 + [" ".join(pair) for pair in zip(tokens, tokens[1:])]
    for word in tokens:
        padded = "_" + word + "_"
        parts.extend(padded[i:i+3] for i in range(len(word)))
    return [1 + crc32(p.encode()) % (BINS-1) for p in parts[:LIMIT]] or [0]


def sentence(tokens):
    return re.sub(r"\s+([.!?,:])", r"\1", " ".join(tokens))
