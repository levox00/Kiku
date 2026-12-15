# Kiku Convo 0.1 · 15 December 2026

## Model selection

The CPU runs used a Ryzen 9 9900X3D on Windows, Python 3.12.10, four training threads and one inference thread. The training code uses seed 73. The same compact checkpoint was reproduced in a second training run, SHA-256 `b16a3283778d5b4776560eefbc24ea08f5f6c49a1131c7d45506a15630a3431f`.

| Development set | Correct act | Exact tool and arguments | No false proposal | Fact present | Checkpoint |
|---|---:|---:|---:|---:|---:|
| Unexpanded, 18 epochs | 26/27 | 6/6 | 31/31 | 5/5 | 3,716,414 B |
| Expanded, 16 epochs | 27/27 | 6/6 | 31/31 | 5/5 | 3,716,414 B |
| Expanded, 16 epochs, int8 features | 27/27 | 6/6 | 31/31 | 5/5 | 1,390,136 B |

The first prototypes incorrectly treated two requests as one poll, copied a trailing request for politeness as an option and confused speaker preferences. Subsequent runs conditioned the decoder on the predicted act, added varied phrasing, normalized variable names and options, and rejected compound commands. The expanded model with int8 features was selected for its smaller table. All development results include examples used for tuning.

## Independent evaluation

The 48 new prompts in holdout-01.json shared zero normalized full strings with the training set. They test a narrow domain, largely using the same semantic categories as training. Counts overlap. Timing repeats do not count as extra quality samples.

| Metric | Result |
|---|---:|
| Dialogue act | 27/31 |
| Exact action and arguments | 6/6 |
| No unintended tool proposal | 42/42 |
| Required value used | 4/5 |
| Missing value explicitly acknowledged | 4/5 |
| Out-of-domain clarification | 5/5 |

The headset question, boss frustration and a nickname question received generic clarification requests. A strategy request triggered a misplaced congratulation. No missing value was invented in the five memory checks. Correct act classification does not establish that an answer is useful or natural. Six successful tool proposals are insufficient to establish reliability in arbitrary calls.

## Latency and resources

- Warm prediction and validation on 288 runs across 48 prompts measured 0.307 ms median and 0.489 ms p95. Checkpoint loading took 8.25 ms.
- The integration run with real Cascade, isolated Rust Brain, a repeated synthetic lookup and local HTTP inference measured 2.70 ms median and 3.97 ms p95 over 32 warm requests. The Windows model server and its Python launcher used a combined 43.0 MiB working set in a snapshot.
- The model runs entirely on CPU. No GPU memory is requested by the model implementation. Total VRAM use during gaming and FPS impact were not measured.
- These times exclude ASR, TTS, networked Discord playback and initial process launch. No human-rated call or live tool execution with Kiku Convo was performed. MiMo remains a separate hosted model.

## Next experiments

Keep the held-out prompts out of training. Test independently authored German paraphrases, short follow-up questions and ambiguous requests across speaker changes. Report both the predicted act and whether the spoken answer fits. Require explicit permission before changing any live provider or using real conversations for training.
