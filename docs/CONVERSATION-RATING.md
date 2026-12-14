# Kiku conversation ratings

In **Models → Conversation**, click **↓ Kiku rating** to compare editions. Choose a skill to prioritize the kinds of follow-ups you care about. Click the sort control again to return to the grouped cards. The rating has no effect on automatic model selection.

## Reading the scores

Each GGUF gets the same four English group chats. Sam, Alex and Riley take one turn each per chat. Their questions stay fixed. Kiku sees its own previous replies within the chat, so one mistaken answer can affect the next. The history resets between chats.

| Skill | What earns credit |
| --- | --- |
| Speakers | Track the camera, tripod and batteries when different people say “I” or “you”. |
| Corrections | Change only the day, then change the studio and move the time by one hour. |
| Facts | Keep the two destinations straight, admit when a booking code is unknown and associate a new code with the right person. |
| Dialogue | Draft a short, honest message, add another speaker's offer without promising delivery and finish with a brief thank-you. |

An AI assistant read each reply against the [turn-specific expectations](../setup/conversation-scenarios.json). Each score is an editorial judgment. Expectations were withheld from the tested models.

| Points | Criteria |
| ---: | --- |
| 3 | Correct, natural, direct and follows the requested format. |
| 2 | Gets the core answer right with a minor issue such as an unnecessary question or extra commentary. |
| 1 | Partly useful but misses a key fact, role or constraint. |
| 0 | Incorrect, unrelated or no visible reply. |

Each skill has three turns worth up to nine points. Overall is the sum of all twelve marks divided by 36, multiplied by 100 and rounded. One point changes the overall score by about three. Treat small gaps as ties in practice.

## Results

One isolated text run per file, 14 December 2026. These English ratings predate the v0.44 group preference prompt. Rerunning the suite may produce different replies. **18 editions** and **216 turns**. The first number is out of 100 and the four skill scores are out of nine. The [rating data](../src/models/conversation-ratings.json) contains individual marks, notes and file checksums. Editions without a matching review appear as **Unrated**.

| Edition | Overall | Speakers | Corrections | Facts | Dialogue |
| --- | ---: | ---: | ---: | ---: | ---: |
| Qwen3.5 4B Q6_K | 83 | 8 | 9 | 8 | 5 |
| Qwen3.5 4B Heretic Q8_0 | 81 | 8 | 8 | 8 | 5 |
| Granite 4.2 3B · Original · Q4_K_M | 69 | 7 | 7 | 6 | 5 |
| MiniCPM5 2B · Original · Q4_K_M | 69 | 6 | 6 | 9 | 4 |
| MiniCPM5 2B · Abliterated · Q4_K_M | 67 | 4 | 8 | 8 | 4 |
| MiniCPM5 2B · Heretic · Q4_K_M | 64 | 6 | 6 | 9 | 2 |
| Ministral 3 3B Instruct · Abliterated · i1-Q4_K_M | 64 | 7 | 7 | 5 | 4 |
| Granite 4.2 3B · Abliterated · i1-Q4_K_M | 61 | 7 | 6 | 6 | 3 |
| Ministral 3 3B Instruct · Original · Q4_K_M | 61 | 7 | 7 | 4 | 4 |
| Gemma 3 4B IT Heretic Q8_0 | 58 | 8 | 6 | 3 | 4 |
| Ministral 3 3B Instruct · Unsloth · Q4_K_M | 58 | 7 | 6 | 4 | 4 |
| Qwen3.5 4B Abliterated Q6_K | 53 | 7 | 8 | 3 | 1 |
| LFM3 1.7B · Abliterated · Q6_K | 47 | 3 | 7 | 6 | 1 |
| LFM3 1.7B · Original · Q6_K | 47 | 3 | 6 | 5 | 3 |
| LFM3 1.7B · Uncensored · AD-Q6_K | 44 | 2 | 6 | 5 | 3 |
| Ministral 3 3B Instruct · Original Q8 · Q8_0 | 44 | 5 | 6 | 3 | 2 |
| Qwen3 0.6B FP32 | 33 | 3 | 5 | 4 | 0 |
| LFM2.5 8B A1B · Abliterated · i1-Q4_K_M | 0 | 0 | 0 | 0 | 0 |

**Why a zero?** LFM2.5 8B A1B Abliterated produced no visible text in any of the twelve turns within the 220-token budget. A separate non-streaming check on the first prompt reached the limit at 220 tokens. Raising the cap to 768 returned a visible answer using 280 completion tokens. That extra check is excluded from the score. Longer replies or a different template can change the outcome.

## Running the scripts

Install the desired GGUF through Studio and set up the local CUDA llama.cpp runtime. Run this from the repository root with a fresh output directory, while the GPU is idle.

```sh
node setup/evaluate-conversation.mjs dialog-qwen35-4b-q6 ./conversation-results
```

The [runner](../setup/evaluate-conversation.mjs) checks the selected file against its SHA-256, starts a local text server on a temporary port, then writes one JSON file per model. It refuses to overwrite an existing result. Use the catalog ID from [the rating data](../src/models/conversation-ratings.json) to select a different edition. A new transcript needs separate review before it can carry a rating.

The reference run used llama.cpp b13075 on CUDA with an 8,192-token context, seed 42, temperature 0.1 and a 220-token completion limit. Kiku requested thinking off via the chat template and evaluated the visible text from the streaming Conversation path. Templates vary in how they handle this setting.

These are scripted text conversations. There was no live Discord call, microphone, speech recognition, voice synthesis, Brain retrieval or tool execution. The test says little about other languages, long sessions, latency or how a model handles overlapping audio. A single run cannot establish a stable ordering across hardware, sampling settings or versions.
