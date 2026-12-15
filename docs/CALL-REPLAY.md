# Call replay

Rehearse a group call without joining Discord. The command-line simulator drives Kiku's transcript routing, group reply decisions and Cascade. The HTML report opens in a browser and works offline.

![Call replay showing five synthetic speakers, a side conversation, an interruption and an injected provider outage](media/kiku-call-replay.png)

## Start offline

Run these commands from a checkout with the Node dependencies installed. Use PowerShell 7 or a shell that writes UTF-8 output.

```powershell
node setup/simulate-calls.mjs
node setup/simulate-calls.mjs --html > call-replay.html
```

Open `call-replay.html` to filter by call, speaker or outcome. The default scenario advances a virtual clock by three seconds for each of 600 statements across ten calls. **Listened** means that the group filter deliberately withheld a reply. **Interrupted** and **Injected outage** mark planned tests. The command returns a nonzero exit code for unexpected outcomes, missing input, misplaced Brain writes or stale audio callbacks.

| Option | What it changes |
| --- | --- |
| `--participants 5` | Choose 2–10 synthetic speakers. The first three share a display name. |
| `--calls 10` | Start 1–100 separate conversations. |
| `--turns 60` | Schedule 1–1,000 statements per conversation. |
| `--realtime` | Pace statements three seconds apart in wall time. |
| `--details` | Include all turns in JSON. The default JSON lists the first 20 unexpected turns. |
| `--html` | Generate a self-contained, filterable report with all turns. |

To exercise a single session for 30 minutes, run the following command and wait for it to complete.

```powershell
node setup/simulate-calls.mjs --calls 1 --turns 600 --realtime --details > long-call.json
```

## Ask DeepSeek through 9Router

This optional run sends **synthetic conversation text** to an external provider via the [9Router gateway](STUDIO.md#conversation-api). Check gateway routing, costs and provider policies first. The simulator checks for `tokenrouter/deepseek/deepseek-v4.1-flash-1017-free` and stops if it is unavailable. It never selects a different model. The gateway may have its own forwarding settings. If authentication is required, set `KIKU_9ROUTER_API_KEY` in the shell environment. The command does not load Studio settings or read the user's Brain.

```powershell
node setup/simulate-calls.mjs --deepseek --html > deepseek-replay.html
```

The live run uses a fixed script instead of the offline call counts. Three speakers named Alex share four facts, including one correction. Each question starts with the same statements. Check the actual wording alongside the keyword flags. A keyword can occur in an incorrect answer. The process stops early on an empty or failed turn. **Median first text** measures the first visible stream chunk, which can contain several tokens. **Median voice handoff** ends when the synthetic voice receives text. Neither measurement includes microphone capture, recognition, synthesis or loudspeaker delay.

## Scope of the checks

- The replay starts with finalized text. It can exercise ten virtual speakers even though the default local ASR hub currently admits eight concurrent streams. Native Nemotron has its own single-speaker limit.
- Offline mode scripts provider output, injects HTTP 503 responses and checks recovery. The clock drives turn decisions. No real Discord client logs in, no moderation actions are sent and no voice model runs.
- The speaker IDs, names, model inputs and responses shown in the report belong to the simulation. Data stays in the generated report. Treat model responses as untrusted text.
- The simulator checks writes at the Brain interface. Run `cargo test --manifest-path Brain_Cascade_Starter/Cargo.toml --test call_replay` for the separate SQLite test. It reopens a temporary database across ten sessions and checks source evidence, review, relationships, retrieval and revocation using deterministic extraction proposals.
- `node --test test/simulate-calls.test.js test/integrations.test.js test/integration-actions.test.js` covers group chat, tool permissions and failure recovery with local fixtures.

## Check local memory extraction

The optional Rust test needs an existing compatible local Brain server on loopback port 8082. It sends a synthetic bilingual conversation directly to that server. Three people use the same display name. The test checks source quotes, speaker IDs, review status and rejection of a hypothetical statement. It does not require the model to find every fact.

```powershell
cargo test --manifest-path Brain_Cascade_Starter/Cargo.toml --test call_replay -- --ignored --nocapture
```

The Brain service embeds the extraction instructions and schema at build time. Rebuild it after updating the checkout. The changes apply to new processing and leave previously saved entries untouched.

```powershell
cargo build --manifest-path Brain_Cascade_Starter/Cargo.toml --release --locked
```
