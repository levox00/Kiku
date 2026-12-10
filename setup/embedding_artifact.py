"""Detect local E5 exports that no longer match their source files."""
import json


def signature(path):
    info = path.stat()
    return [info.st_size, info.st_mtime_ns]


def source_signatures(model_dir):
    required = ('config.json', 'tokenizer.json', 'model.safetensors')
    optional = ('tokenizer_config.json', 'special_tokens_map.json', 'sentencepiece.bpe.model')
    sources = {name: signature(model_dir / name) for name in required}
    for name in optional:
        path = model_dir / name
        if path.is_file():
            sources[name] = signature(path)
    return sources


def manifest_path(artifact):
    return artifact.with_suffix('.onnx.json')


def export_manifest(sources, artifact):
    return {'version': 1, 'source': sources, 'artifact': signature(artifact)}


def matches_source(model_dir, artifact):
    try:
        record = json.loads(manifest_path(artifact).read_text(encoding='utf-8'))
        return record == export_manifest(source_signatures(model_dir), artifact)
    except (OSError, ValueError):
        return False
