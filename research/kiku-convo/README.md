# Kiku Convo 0.1 · research preview

Kiku Convo is a small German voice dialogue model for a limited set of Discord and gaming situations. It is an experiment on the `codex/kiku-convo` branch. Studio 0.52.0 continues to use the conversation provider you selected. The Windows installer does not include this checkpoint.

## What it learns

The 928,258 parameters start from random weights. A hashed word, bigram and character trigram encoder predicts one of 46 dialogue acts. A conditional GRU produces the response one word at a time. Names, poll choices and approved facts are inserted in typed slots. The model learns from a small bank of authored replies, so the wording repeats. It lacks general world knowledge, long-term reasoning, multilingual fluency and a general-purpose tool planner.

Training uses [authored synthetic dialogue](dialogues.txt). Each line gives a dialogue act, a set of paraphrases and two short responses. The generator expands placeholders with fictional values. This run used 4,140 rows, including 3,296 distinct prompt strings. It used no pretrained weights, user conversations, Brain exports, Discord history or API-generated training answers.

The mobile-sized checkpoint uses int8 for the embedding table and float32 for the decoder. The NumPy runtime runs on CPU and has no CUDA code path. ASR, TTS, Brain and games have their own memory costs.

## Integration

- [Cascade](../../src/cascade.js) retrieves memories with Kiku's current audience and scope. The opt-in loopback route passes only the utterance, typed facts attributed to the same speaker and an eligible prior private reply. A failed retrieval never widens the audience. The model has no database access or memory write permission.
- The model recognizes five limited categories of personal facts. It can ask for clarification when a name, drink, food, game or color is unknown. A matching predicate and a single unambiguous short value are required.
- The action head supports poll, team split, private room, join and self-nickname proposals. [convo.py](convo.py) checks confidence, literal arguments, direct requests and allowed actions. [serve.py](serve.py) supports Kiku's structured requests and a subset of function tool calls. The normal [Kiku action parser](../../src/integration-action-tools.js), policy and permission checks still govern execution. No ID, role grant, punitive action or arbitrary code is executed by the model. Moderation evidence defaults to rejection.
- The endpoint binds only to 127.0.0.1. It requires a bearer key and returns complete JSON replies, including for stream requests. No remote fallback is configured. The model does not read conversation logs or persist transcripts.

## Reproduce

From the repository root, use a dedicated Python 3.12 environment. The measured Windows build used NumPy 2.5.5 and PyTorch 2.11.0+cu128 with CUDA disabled. Inference requires only NumPy. Use a new output directory for each run. Training automatically runs the development benchmark.

~~~powershell
python -m venv .venv-convo
$python = ".\.venv-convo\Scripts\python.exe"
& $python -m pip install -r research/kiku-convo/requirements.txt
$env:CUDA_VISIBLE_DEVICES = "-1"
$dir = "research/kiku-convo"
& $python "$dir/train.py" "$dir/target/base" --baseline --epochs 18
& $python "$dir/train.py" "$dir/target/fp32"
& $python "$dir/train.py" "$dir/target/q8" --int8-features
& $python "$dir/bench.py" "$dir/target/q8"
~~~

The exporter checks the runtime's GRU gate order against PyTorch logits. Training records input hashes, seed, loss and checkpoint digest. The benchmark records predictions, tool proposals and counts. Keep weights and generated reports under ignored target directories. Use the independent [0.1 evaluation](holdout-01.json) only for reproducing a frozen result. Develop new test families for later candidates.

For a real local integration check, install the project's Node dependencies and build Brain. The test starts an isolated Rust Brain service and a short-lived model server. It seeds a fictional fact, checks scope denial with an extra listener, returns to the first audience and exercises the production proposal parser. It sends nothing to Discord.

~~~powershell
npm ci
cargo build --release --locked --manifest-path Brain_Cascade_Starter/Cargo.toml
node research/kiku-convo/integration.mjs research/kiku-convo/target/q8 Brain_Cascade_Starter/target/release/brain-cascade.exe $python
node --test test/kiku-convo.test.js
~~~

For an explicit test on a configured developer checkout with a private test guild, stop any other host using that token first. Run `serve.py CHECKPOINT --studio-host` with that Python environment. It starts the existing launcher using a process-local HARU_DIALOG_URL and random key. The override expires with the process. Do not copy a personal database into the checkout. The research model is not approved as a default for live calls.

See [the measurements and limitations](RESULTS.md).
