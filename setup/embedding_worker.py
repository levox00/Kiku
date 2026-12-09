"""Local multilingual-e5-small CPU reranker; no raw text is persisted."""
import contextlib
import json
import os
import sys
from pathlib import Path
os.environ['HF_HUB_OFFLINE'] = '1'
os.environ['TRANSFORMERS_OFFLINE'] = '1'
sys.stdin.reconfigure(encoding='utf-8')
sys.stdout.reconfigure(encoding='utf-8')
model_dir=Path(sys.argv[1]).resolve(strict=True)
with contextlib.redirect_stdout(sys.stderr):
    import torch
    from transformers import AutoModel, AutoTokenizer
    torch.set_num_threads(4)
    torch.set_num_interop_threads(2)
    tokenizer=AutoTokenizer.from_pretrained(str(model_dir),local_files_only=True)
    model=AutoModel.from_pretrained(str(model_dir),local_files_only=True).eval().to('cpu')
print(json.dumps({'ready':True}),flush=True)
for line in sys.stdin:
    request_id=None
    try:
        req=json.loads(line);request_id=req['id']
        query=str(req['query'])[:500]
        docs=[str(x)[:500] for x in req['passages'][:50]]
        if not query or not docs: raise ValueError('query and passages are required')
        with contextlib.redirect_stdout(sys.stderr),torch.inference_mode():
            encoded=tokenizer(['query: '+query]+['passage: '+x for x in docs],max_length=256,padding=True,truncation=True,return_tensors='pt')
            output=model(**encoded).last_hidden_state
            mask=encoded['attention_mask'].unsqueeze(-1)
            embeddings=(output*mask).sum(dim=1)/mask.sum(dim=1).clamp(min=1)
            embeddings=torch.nn.functional.normalize(embeddings,p=2,dim=1)
            scores=(embeddings[1:]@embeddings[0]).tolist()
        print(json.dumps({'id':request_id,'scores':scores}),flush=True)
    except Exception as exc:
        print(json.dumps({'id':request_id,'error':str(exc)[:180]}),flush=True)
