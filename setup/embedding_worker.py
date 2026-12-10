"""Local multilingual-e5-small CPU reranker; no raw text is persisted."""
import contextlib
from collections import OrderedDict
from hashlib import sha256
import json
import os
import sys
from pathlib import Path
from embedding_artifact import matches_source
os.environ['HF_HUB_OFFLINE'] = '1'
os.environ['TRANSFORMERS_OFFLINE'] = '1'
sys.stdin.reconfigure(encoding='utf-8')
sys.stdout.reconfigure(encoding='utf-8')
model_dir = Path(sys.argv[1]).resolve(strict=True)
preferred = sys.argv[2] if len(sys.argv) > 2 else 'auto'
onnx_model = model_dir / 'kiku-e5.onnx'


def load_onnx():
    import onnxruntime as ort
    from tokenizers import Tokenizer
    options = ort.SessionOptions()
    options.intra_op_num_threads = 4
    options.inter_op_num_threads = 1
    options.add_session_config_entry('session.intra_op.allow_spinning', '0')
    options.add_session_config_entry('session.inter_op.allow_spinning', '0')
    session = ort.InferenceSession(str(onnx_model), options, providers=['CPUExecutionProvider'])
    tokenizer = Tokenizer.from_file(str(model_dir / 'tokenizer.json'))
    tokenizer.enable_truncation(max_length=256)
    tokenizer.enable_padding(pad_id=tokenizer.token_to_id('<pad>'), pad_token='<pad>')

    def encode(texts):
        tokens = tokenizer.encode_batch(texts)
        return session.run(['embedding'], {
            'input_ids': np.array([item.ids for item in tokens], dtype=np.int64),
            'attention_mask': np.array([item.attention_mask for item in tokens], dtype=np.int64),
        })[0]

    return encode


def load_torch():
    import torch
    from transformers import AutoModel, AutoTokenizer
    torch.set_num_threads(4)
    torch.set_num_interop_threads(2)
    tokenizer = AutoTokenizer.from_pretrained(str(model_dir), local_files_only=True)
    model = AutoModel.from_pretrained(str(model_dir), local_files_only=True).eval().to('cpu')

    def encode(texts):
        with torch.inference_mode():
            encoded = tokenizer(texts, max_length=256, padding=True, truncation=True, return_tensors='pt')
            output = model(**encoded).last_hidden_state
            mask = encoded['attention_mask'].unsqueeze(-1)
            pooled = (output * mask).sum(dim=1) / mask.sum(dim=1).clamp(min=1)
            return torch.nn.functional.normalize(pooled, p=2, dim=1).numpy()

    return encode


with contextlib.redirect_stdout(sys.stderr):
    import numpy as np
    encode = None
    runtime = 'torch'
    verified_onnx = preferred != 'torch' and matches_source(model_dir, onnx_model)
    if preferred == 'onnx' and not verified_onnx:
        raise RuntimeError('The verified E5 ONNX export is missing or stale.')
    if verified_onnx:
        try:
            encode = load_onnx()
            runtime = 'onnx'
        except Exception:
            if preferred == 'onnx':
                raise
    if encode is None:
        encode = load_torch()
print(json.dumps({'ready': True, 'backend': runtime}), flush=True)

# The caller supplies only currently authorized passages on each request.
# Keep a bounded, process-local cache of vectors keyed by passage hash.
# Only vectors for passages in the current request participate in ranking.
passage_cache = OrderedDict()
MAX_CACHED_PASSAGES = 512


def select_passages(vectors, scores, limit):
    # Maximal marginal relevance. Keep the highest-scoring passage first,
    # then penalize candidates that repeat information already selected.
    selected = []
    remaining = scores.copy()
    closest = np.full_like(scores, -1.0)
    for _ in range(min(limit, len(scores))):
        index = int(np.argmax(remaining))
        selected.append(index)
        closest = np.maximum(closest, vectors @ vectors[index])
        remaining = 0.8 * scores - 0.2 * closest
        remaining[selected] = -np.inf
    return [{'index': index, 'score': float(scores[index])} for index in selected]


def get_passage_vectors(docs, query=None, limit=None):
    passages = {'passage: ' + text: sha256(text.encode('utf-8')).digest() for text in docs}
    missing = {text: key for text, key in passages.items() if key not in passage_cache}
    query_vector = None
    inputs = list(missing) if query is None else ['query: ' + query, *missing]
    if inputs:
        vectors = encode(inputs)
        if query is not None:
            query_vector, vectors = vectors[0], vectors[1:]
        for key, vector in zip(missing.values(), vectors):
            passage_cache[key] = vector.copy()
    for key in passages.values():
        passage_cache.move_to_end(key)
    while len(passage_cache) > MAX_CACHED_PASSAGES:
        passage_cache.popitem(last=False)
    if query_vector is None:
        return len(missing)
    vectors = np.stack([passage_cache[passages['passage: ' + text]] for text in docs])
    scores = vectors @ query_vector
    return scores.tolist() if limit is None else select_passages(vectors, scores, limit)

for line in sys.stdin:
    request_id = None
    try:
        req = json.loads(line)
        request_id = req['id']
        docs = [str(text)[:500] for text in req['passages'][:50]]
        prime = req.get('prime') is True
        query = None if prime else str(req.get('query', ''))[:500]
        limit = req.get('limit')
        if limit is not None and (type(limit) is not int or limit < 0):
            raise ValueError('limit must be a nonnegative integer')
        if not docs or query == '':
            raise ValueError('query and passages are required')
        with contextlib.redirect_stdout(sys.stderr):
            result = get_passage_vectors(docs, query, limit)
        field = 'primed' if prime else ('scores' if limit is None else 'selection')
        print(json.dumps({'id': request_id, field: result}), flush=True)
    except Exception as exc:
        print(json.dumps({'id': request_id, 'error': str(exc)[:180]}), flush=True)
