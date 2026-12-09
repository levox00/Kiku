"""Download only the actual official Haru-4B checkpoint. Keep it across starts."""
from pathlib import Path
import hashlib
import json
import shutil
import sys
from huggingface_hub import snapshot_download

REPO = 'higurashi-ai/Haru-4B'
WEIGHTS_SHA256 = 'ad2c3534ef6bd88525e22e5da3ac4fb739368406bf3b1c852cbafbade647c0fa'
REVISION = '8d6e83b'
FILES = ('config.json', 'model.safetensors', 'tokenizer.json', 'tokenizer_config.json')

def valid(root):
    return all((root / p).is_file() and (root / p).stat().st_size > 0 for p in FILES) and (root / 'model.safetensors').stat().st_size > 9_000_000_000

def main():
    root = Path(sys.argv[1]).resolve()
    root.mkdir(parents=True, exist_ok=True)
    marker = root / '.download-complete.json'
    if marker.is_file() and valid(root):
        try:
            info = json.loads(marker.read_text(encoding='utf-8'))
            stat = (root / 'model.safetensors').stat()
            if info == {'repo': REPO, 'revision': REVISION, 'sha256': WEIGHTS_SHA256, 'size': stat.st_size, 'mtime_ns': stat.st_mtime_ns}:
                print('Haru-4B checkpoint already downloaded.', flush=True)
                return
        except (ValueError, OSError):
            pass
    if not valid(root) and shutil.disk_usage(root).free < max(2_000_000_000, 13_000_000_000 - ((root/'model.safetensors').stat().st_size if (root/'model.safetensors').is_file() else 0)):
        raise SystemExit('Not enough disk space for Haru-4B. Free at least 13 GB for the model download.')
    print('Downloading official Haru-4B (about 10.6 GB)...', flush=True)
    snapshot_download(repo_id=REPO, revision=REVISION, local_dir=str(root), allow_patterns=list(FILES), max_workers=2)
    if not valid(root):
        raise SystemExit('Model download incomplete; restart to retry.')
    weights = root / 'model.safetensors'
    print('Verifying model checksum...', flush=True)
    with weights.open('rb') as f:
        actual = hashlib.file_digest(f, 'sha256').hexdigest()
    if actual != WEIGHTS_SHA256:
        raise SystemExit('Model checksum mismatch. Delete the damaged model file and retry; do not load it.')
    stat = weights.stat()
    temp = root / '.download-complete.tmp'
    temp.write_text(json.dumps({'repo': REPO, 'revision': REVISION, 'sha256': actual, 'size': stat.st_size, 'mtime_ns': stat.st_mtime_ns}), encoding='utf-8')
    temp.replace(marker)

if __name__ == '__main__':
    main()
