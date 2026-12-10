"""Export the installed multilingual E5 weights and check CPU inference parity."""
import argparse
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory

os.environ.update(HF_HUB_OFFLINE='1', TRANSFORMERS_OFFLINE='1')

import onnxruntime as ort
import torch
from tokenizers import Tokenizer
from transformers import AutoModel, AutoTokenizer
from embedding_artifact import export_manifest, manifest_path, source_signatures


class E5Encoder(torch.nn.Module):
    def __init__(self, encoder):
        super().__init__()
        self.encoder = encoder

    def forward(self, input_ids, attention_mask):
        states = self.encoder(input_ids, attention_mask=attention_mask).last_hidden_state
        mask = attention_mask.unsqueeze(-1)
        pooled = (states * mask).sum(dim=1) / mask.sum(dim=1).clamp(min=1)
        return torch.nn.functional.normalize(pooled, p=2, dim=1)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('model_dir', type=Path)
    cli.add_argument('output', type=Path)
    args = cli.parse_args()
    model_dir = args.model_dir.resolve(strict=True)
    output = args.output.resolve()
    if output.exists():
        raise FileExistsError(f'Export already exists: {output}')
    sources = source_signatures(model_dir)
    tokenizer = AutoTokenizer.from_pretrained(model_dir, local_files_only=True)
    encoder = E5Encoder(AutoModel.from_pretrained(model_dir, local_files_only=True, attn_implementation='eager')).eval()
    names = ['input_ids', 'attention_mask']
    runtime_tokenizer = Tokenizer.from_file(str(model_dir / 'tokenizer.json'))
    runtime_tokenizer.enable_truncation(max_length=256)
    runtime_tokenizer.enable_padding(pad_id=tokenizer.pad_token_id, pad_token=tokenizer.pad_token)

    def tokenize(texts):
        tokens = tokenizer(texts, padding=True, truncation=True, max_length=256, return_tensors='pt')
        return tuple(tokens[name] for name in names)

    torch.set_num_threads(4)
    with TemporaryDirectory(prefix='e5-export-', dir=output.parent) as temp:
        candidate = Path(temp) / 'candidate.onnx'
        with torch.no_grad():
            torch.onnx.export(encoder, tokenize(['query: hello world', 'passage: a small test']), str(candidate),
                              input_names=names, output_names=['embedding'], dynamo=False, opset_version=17,
                              dynamic_axes={name: {0: 'batch', 1: 'sequence'} for name in names} | {'embedding': {0: 'batch'}})
        options = ort.SessionOptions()
        options.intra_op_num_threads = 4
        session = ort.InferenceSession(str(candidate), options, providers=['CPUExecutionProvider'])
        comparisons = [
            ['query: Was esse ich gerne?', 'passage: Ich mag Kirschen.', 'passage: Ich fahre mit dem Rad.'],
            ['query: What color is my bike?', 'passage: My bicycle is purple.', 'passage: I like jasmine tea.'],
            ['query: 京都で何を食べましたか？'],
            ['query: ' + ('testing truncation in an unusually long input. ' * 50)],
        ]
        with torch.no_grad():
            for texts in comparisons:
                inputs = tokenize(texts)
                tokens = runtime_tokenizer.encode_batch(texts)
                if inputs[0].tolist() != [item.ids for item in tokens] or inputs[1].tolist() != [item.attention_mask for item in tokens]:
                    raise ValueError('ONNX worker tokenizer differs from the original tokenizer.')
                actual, = session.run(['embedding'], {name: tensor.numpy() for name, tensor in zip(names, inputs)})
                torch.testing.assert_close(torch.from_numpy(actual), encoder(*inputs), rtol=0.001, atol=0.0001)
        del session
        if source_signatures(model_dir) != sources:
            raise RuntimeError('Source files changed during export.')
        receipt = manifest_path(candidate)
        receipt.write_text(json.dumps(export_manifest(sources, candidate)), encoding='utf-8')
        candidate.replace(output)
        receipt.replace(manifest_path(output))
    print(f'Exported and checked {output}')


if __name__ == '__main__':
    main()
