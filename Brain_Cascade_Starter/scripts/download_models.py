#!/usr/bin/env python3
"""Downloads model weights only. No shell execution or dependency installation."""
import argparse, hashlib, json, shutil, tarfile, tempfile, time, urllib.request
from pathlib import Path
ROOT = Path(__file__).resolve().parents[1]

def sha256(path):
    with path.open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest() if hasattr(hashlib, 'file_digest') else _sha(f)

def _sha(f):
    h=hashlib.sha256()
    for block in iter(lambda:f.read(1024*1024),b''): h.update(block)
    return h.hexdigest()

def within(root, rel):
    p=(root/rel).resolve()
    if not p.is_relative_to(root.resolve()) or p==root.resolve(): raise ValueError(f'unsafe path: {rel}')
    return p

def validate(path, spec):
    if not path.is_file() or path.stat().st_size<spec['min_bytes']: raise ValueError(f'missing/truncated: {path.name}')
    if spec['path'].endswith('.gguf'):
        with path.open('rb') as f:
            if f.read(4)!=b'GGUF': raise ValueError('invalid GGUF magic')
    if spec['path'].endswith('.json'): json.loads(path.read_text(encoding='utf-8'))
    digest=sha256(path)
    if spec.get('sha256') and digest!=spec['sha256']: raise ValueError('upstream SHA256 mismatch')
    return digest

def download(spec, root, verify=False):
    path=within(root,spec['path']); path.parent.mkdir(parents=True,exist_ok=True)
    receipt=path.with_name(path.name+'.receipt.json')
    if path.exists():
        digest=validate(path,spec)
        if receipt.exists() and json.loads(receipt.read_text())['sha256']!=digest: raise ValueError(f'local file changed: {path}')
    elif verify: raise FileNotFoundError(path)
    else:
        tmp=path.with_name(path.name+'.part')
        for attempt in range(3):
            try:
                request=urllib.request.Request(spec['url'],headers={'User-Agent':'BrainCascadeStarter/0.1'})
                with urllib.request.urlopen(request,timeout=90) as r,tmp.open('wb') as f:
                    if not r.url.startswith('https://'): raise ValueError('insecure redirect')
                    shutil.copyfileobj(r,f,1024*1024)
                digest=validate(tmp,spec); tmp.replace(path);break
            except Exception:
                tmp.unlink(missing_ok=True)
                if attempt==2: raise
                time.sleep(2**attempt)
    if not verify:
        receipt.write_text(json.dumps({'url':spec['url'],'sha256':digest,'bytes':path.stat().st_size},indent=2))
    if 'extract_dir' in spec: unpack(path,within(root,spec['extract_dir']),spec['required'],verify)
    print(f'OK {spec["role"]}: {spec["path"]}',flush=True)

def unpack(archive, dest, required, verify=False):
    # Only extract the four specifically required files; never follow archive links.
    if dest.exists():
        if not all((dest/n).is_file() and (dest/n).stat().st_size>0 for n in required): raise ValueError('incomplete extraction; move directory aside and retry')
        manifest=json.loads((dest/'extraction.json').read_text())
        if manifest['archive_sha256']!=sha256(archive) or any(sha256(dest/n)!=manifest['files'][n] for n in required): raise ValueError('extracted model mismatch')
        return
    if verify: raise FileNotFoundError(dest)
    dest.parent.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(dir=dest.parent) as temp:
        stage=Path(temp)/'stage';stage.mkdir();seen=set()
        with tarfile.open(archive,'r:bz2') as tar:
            for m in tar:
                n=Path(m.name).name
                if n not in required:continue
                if not m.isfile() or n in seen or m.size<=0 or m.size>3_000_000_000:raise ValueError('invalid archive member')
                with tar.extractfile(m) as src,(stage/n).open('wb') as out: shutil.copyfileobj(src,out)
                seen.add(n)
        if seen!=set(required):raise ValueError(f'missing files: {set(required)-seen}')
        (stage/'extraction.json').write_text(json.dumps({'archive_sha256':sha256(archive),'files':{n:sha256(stage/n) for n in required}}))
        stage.rename(dest)

def main():
    p=argparse.ArgumentParser();p.add_argument('--root',type=Path,default=ROOT/'models');p.add_argument('--verify-only',action='store_true');p.add_argument('--dry-run',action='store_true');p.add_argument('--roles',nargs='+');a=p.parse_args()
    specs=json.loads((ROOT/'config/models.json').read_text())['models']; roles={s['role'] for s in specs}
    if a.roles and not set(a.roles)<=roles:p.error('unknown model role')
    for s in specs:
        if a.roles and s['role'] not in a.roles: continue
        if a.dry_run:print(s['path'],s['url']);continue
        download(s,a.root.resolve(),a.verify_only)
if __name__=='__main__':main()
