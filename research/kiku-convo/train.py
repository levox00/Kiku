"""Train an encoder and conditional autoregressive GRU with fresh random weights."""
import argparse
import hashlib
import json
import random
import re
import time
from pathlib import Path

import numpy as np
import torch
from torch import nn
from torch.nn import functional as F

from features import features, words, BINS, LIMIT

HERE = Path(__file__).parent
N = 96
PAD = 0


class Convo(nn.Module):
    def __init__(self, vocabulary, acts):
        super().__init__()
        self.bag = nn.Embedding(BINS, N, padding_idx=PAD)
        self.encode = nn.Linear(N, N)
        self.act = nn.Linear(N, acts)
        self.condition = nn.Embedding(acts, N)
        self.embed = nn.Embedding(vocabulary, 48, padding_idx=PAD)
        self.decode = nn.GRU(N+48, N, batch_first=True)
        self.head = nn.Linear(N, vocabulary)

    def forward(self, x, y, labels=None):
        mask = x.ne(0)
        pool = self.bag(x).sum(1) / mask.sum(1, keepdim=True).clamp(min=1).sqrt()
        h = torch.tanh(self.encode(F.dropout(pool, 0.1, self.training)))
        logits = self.act(h)
        # Keep the spoken decoder and the predicted action consistent.
        h = torch.tanh(.25*h + self.condition(labels if labels is not None else logits.argmax(1)))
        ctx = h[:, None, :].expand(-1, y.size(1), -1)
        out, _ = self.decode(torch.cat([self.embed(y), ctx], -1), h[None])
        return logits, self.head(out)


def dataset(seed, expanded):
    rng = random.Random(seed)
    rows = []
    for line in (HERE/'dialogues.txt').read_text('utf8').splitlines():
        if not line or line.startswith('#'):
            continue
        act, variants, primary, alt = line.split('|')
        for q in variants.split('/'):
            for idx in range(12 if expanded else 5):
                def pick(options):
                    return rng.choice(options.split('/'))
                a = pick("Pizza/Rot/Minecraft/Regen/Schach/Blau/Eis/Paris")
                b = pick("Sushi/Gelb/Roblox/Sonne/Karten/Grün/Kuchen/Rom")
                item = pick("Nico/Mia/Coco/Ben/Lena/Kaffee/Tee/Blau/Minecraft/Mango/Jo/Ida/Wien/Rocket League/Valorant")
                prompt = q.replace('@a', a).replace('@b', b).replace('@item', item)
                if expanded and idx >= 3:
                    prefix = pick("//kiku /hey /hey kiku /sag mal /also /äh /du /kurz /na /bitte /ok /kannst du /ich wollte fragen ")
                    if act=='poll':
                        prompt = prompt.replace('eine ',pick("eine /bitte eine /uns eine /mal eine "))
                    suffix = pick("/// bitte/ mal/ jetzt/ kiku/ eigentlich/ oder so/ gerade/ kurz/ im call")
                    prompt = prefix + prompt + suffix
                rows.append((prompt, act, words(alt if idx % 4 == 3 else primary)))
    return rows


def train(output, seed, epochs, expanded, compact):
    output.mkdir(parents=True, exist_ok=False)
    torch.manual_seed(seed)
    torch.set_num_threads(4)
    torch.use_deterministic_algorithms(True)
    rows = dataset(seed, expanded)
    labels = sorted({act for _,act,_ in rows})
    vocab = ['<pad>', '<bos>', '<eos>'] + sorted({t for _,_,ts in rows for t in ts})
    ids = {w:i for i,w in enumerate(vocab)}
    x = torch.zeros((len(rows), LIMIT), dtype=torch.long)
    y = torch.zeros((len(rows), max(len(ts) for _,_,ts in rows)+2), dtype=torch.long)
    a = torch.tensor([labels.index(label) for _,label,_ in rows])
    for i, (q, _, ts) in enumerate(rows):
        f = features(q)
        x[i,:len(f)] = torch.tensor(f)
        y[i,:len(ts)+2] = torch.tensor([1] + [ids[w] for w in ts] + [2])
    net = Convo(len(vocab), len(labels))
    optim = torch.optim.AdamW(net.parameters(), lr=0.005)
    start = time.perf_counter()
    losses = []
    for epoch in range(epochs):
        total = 0
        for ix in torch.randperm(len(x)).split(128):
            optim.zero_grad(set_to_none=True)
            logits, pred = net(x[ix], y[ix,:-1], a[ix])
            loss = F.cross_entropy(logits, a[ix]) + F.cross_entropy(
                pred.flatten(0,1), y[ix,1:].flatten(), ignore_index=PAD)
            loss.backward()
            nn.utils.clip_grad_norm_(net.parameters(), 1.)
            optim.step()
            total += loss.item()*len(ix)
        losses.append(round(total/len(x), 5))
        print(epoch+1, losses[-1], round(time.perf_counter()-start,1), flush=True)
    net.eval()
    weights = {k:v.detach().numpy() for k,v in net.state_dict().items()}
    if compact:
        # Keep the large hashed embedding table in int8. Dequantize only the
        # features in this utterance. The small autoregressive decoder stays FP32.
        bag = weights['bag.weight']
        scale = np.maximum(np.max(np.abs(bag),axis=1,keepdims=True),1e-8)/127
        quantized = np.rint(bag/scale).clip(-127,127).astype(np.int8)
        weights['bag.weight'] = quantized
        weights['bag.scale'] = scale
        with torch.no_grad():
            net.bag.weight.copy_(torch.from_numpy(quantized*scale))
    np.savez(output/'weights.npz', **weights)
    with torch.inference_mode():
        check_act, check_text = net(x[:1], y[:1,:1])
    known = sorted({w for prompt,_,_ in rows for w in re.findall(r"[\w']+",prompt.lower())})
    meta = dict(name="Kiku Convo", format=1, int8_features=compact, vocab=vocab, known=known, labels=labels, seed=seed, epochs=epochs, expanded=expanded,
                training_examples=len(rows), unique_texts=len({r[0] for r in rows}),
                parameters=sum(p.numel() for p in net.parameters()), loss=losses,
                training_seconds=round(time.perf_counter()-start,2), device='cpu',
                torch=torch.__version__, numpy=np.__version__,
                inputs={p:hashlib.sha256((HERE/p).read_bytes()).hexdigest()
                        for p in ('dialogues.txt','features.py','train.py')},
                checkpoint_sha256=hashlib.sha256((output/'weights.npz').read_bytes()).hexdigest(),
                parity=[rows[0][0],check_act.tolist()[0],check_text.tolist()[0][0]])
    (output/'model.json').write_text(json.dumps(meta, ensure_ascii=False), 'utf8')


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('out', type=Path)
    parser.add_argument('--seed', type=int, default=73)
    parser.add_argument('--epochs', type=int, default=16)
    parser.add_argument('--baseline', action='store_true')
    parser.add_argument('--int8-features', action='store_true')
    args = parser.parse_args()
    if args.epochs < 1:
        parser.error('Use at least one epoch')
    train(args.out, args.seed, args.epochs, not args.baseline, args.int8_features)
    # Benchmark in a clean CPU inference process. Never evaluate on a hidden test by default.
    import subprocess
    import sys
    subprocess.run([sys.executable, str(HERE/'bench.py'), str(args.out)], check=True)
