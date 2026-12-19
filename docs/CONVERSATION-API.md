# Conversation API checks

These checks use the same chat-completion adapter as Kiku's Cascade and Discord integrations. They never need a personal Brain database or a connected Discord bot.

## Separate tasks in v0.59.0

An isolated profile used synthetic input with live 9Router requests. GPT-5.4 Nano proposed a correctly attributed city for Brain. Nemotron 3 Ultra proposed the requested nickname without executing an action. A separate local Qwen3.5 2B Q6 worker completed each task with its corresponding schema. Direct OpenRouter routing, key failures and profile restarts used fixtures. No Discord call or real memory database was involved.

## What was observed

In a Windows Studio run, 9Router listed 447 routes. The catalog kept 439 candidates after filtering. This count changes with gateway configuration and does not guarantee streaming or tool support. The route tested was `tokenrouter/deepseek/deepseek-v4.1-flash-1017-free`. The public OpenRouter catalog also responded. Direct OpenRouter completions were simulated. Only the conversation stage used the API.

| Check | Result |
| --- | --- |
| Private relationship | The model used a fictional preferred name in a solo conversation. The group prompts excluded that name. |
| Two participants | Initially the keyword prompt listed two drinks without owners. The semantic prompt also lost the speaker association. After preserving the subject, DeepSeek answered “Mint tea” for Sam and “Cocoa” for Robin. |
| Audience permissions | An isolated Rust Brain service returned a private fact for the authorized listener and rejected the wider audience with HTTP 403. The group prompt contained no private fact. An explicitly shared test scope returned the correct drink through Cascade. |
| Funny and serious rules | The preview allowed a playful trigger for an eligible friend and blocked it below the friendship threshold. The points preview now returns the same receipt that Studio displays. |
| Tool proposals | The model proposed the two requested poll options. The refusal check produced no command. A separate Discord simulation checked two moderation classifications, two independent evidence checks and a poll with its arguments. No action was sent to Discord. |

The network tests use invented text. The semantic ranking scores in the first test are fixtures. The isolated Rust check used seeded records and full-text search. Neither test measures the accuracy of automatic memory extraction from audio.

A first poll request failed JSON parsing. The adapter now accepts a single fenced JSON object and rejects surrounding prose. The exact cause of the first malformed reply was not captured. Repeated probes also exposed a timeout and missing content when the gateway ran out of tokens. Kiku now requests disabled thinking and allows 1,280 completion tokens on this free TokenRouter DeepSeek route. See [DeepSeek's thinking mode controls](https://api-docs.deepseek.com/guides/thinking_mode/). A gateway can still override these settings. Incomplete structured output is rejected. Hosted decisions have a combined 25-second window for classification and verification, with a 20-second limit on argument extraction. Interrupted or outdated decisions are discarded. Tool-specific schema, evidence, audience and permission checks still apply.

## Thinking in API conversations

[OpenCode](STUDIO.md#opencode) uses a named variant from the selected installation. Kiku passes the original variant ID in the model reference. For example, an advertised **none** variant enables **Off**. A low effort level alone does not. The stateless API receives the ordered conversation as a single prompt. Structured responses are requested in that prompt and checked by the existing Brain and Discord parsers.

The [9Router thinking picker](https://github.com/decolua/9router/releases/tag/v0.5.20) uses model suffixes. Studio reads `thinking_levels` and sends the selected suffix only on the request. The stored model ID stays unchanged. Direct [OpenRouter reasoning](https://openrouter.ai/docs/guides/best-practices/reasoning-tokens) uses catalog metadata for required reasoning, supported efforts and token budgets. Studio offers 1,024 to 8,192 token presets where supported and reserves room for the visible reply. A hidden response field does not disable reasoning. Discord planning can use its own route and thinking setting. The speech and planning paths ignore separate reasoning fields.

**Auto** sends no override. **On** preselects the reported default strength, then Medium if available, then the lowest reported strength. Toggle-only models use plain On. Some routes only expose strength levels. Check the choices again after **Fetch models** if the upstream provider changes. Gateway policy, model defaults and timeouts can affect the actual result. An accepted request alone does not establish how many tokens a model used internally.

Two isolated synthetic 9Router requests returned the requested word with HTTP 200 on `oc/deepseek-v4.1-flash-free(low)` and `tokenrouter/deepseek/deepseek-v4.1-flash-1214-free(none)`. Direct OpenRouter catalog discovery was live. Direct OpenRouter generation, strength filtering, restart behavior and non-streaming Discord tool requests were tested with fixtures. The OC Flash structured route reserves at least 1,280 completion tokens because hidden reasoning can consume the previous 400-token allowance.

## Reproduce

Run the offline checks from the repository root with Node.js 22.13 or later and installed dependencies.

```powershell
node --test test/conversation-api.test.js test/integrations.test.js test/moderation.test.js
```

The following checks **send synthetic text through 9Router**. Review gateway routing and costs first. The scripts choose a TokenRouter DeepSeek ID ending in `-free` or `:free` from the live catalog and fail if none is present. If authentication is enabled, supply the gateway key in the process environment as `KIKU_9ROUTER_API_KEY`.

```powershell
node setup/evaluate-conversation-api.mjs --synthetic-9router
$env:KIKU_TEST_SYNTHETIC_9ROUTER = '1'
try {
    node --test --test-name-pattern 'DeepSeek synthetic' test/integrations.test.js
} finally {
    Remove-Item Env:KIKU_TEST_SYNTHETIC_9ROUTER
}
```

The Discord fixture disables REST requests, records actions in memory and uses preview mode. One earlier trial timed out while verifying a playful action and skipped it. The final isolated run passed all 11 conversation checks. In a separate end-to-end preview, the paired requests took 8.54 seconds for serious moderation, 3.87 seconds for playful moderation and 3.91 seconds for poll selection and extraction. These are background tool decisions. They do not measure first audio latency or establish provider reliability.

## Discord tool replay in v0.53

The adapter accepts structured proposals and independently checks permissions and evidence before acting. These checks use the app’s JSON workflow. Native provider function calling was not tested. Recognized roster and game questions have a separate local answer path.

The extended replay checks eight outcomes with invented speech. Two English moderation previews and an English poll are followed by a German poll, criticism of a game, casual conversation, quoted speech and an explicit refusal. The refusal is filtered locally. The fixture blocks Discord REST and sends eligible text to the selected gateway.

On `oc/deepseek-v4.1-flash-free` an initial three-case check returned one usable preview. One evidence check rejected the example and one returned no content. With clearer evidence instructions and a larger structured output budget, one run passed 8/8. A repeat passed 6/8 with two HTTP 429 errors. No Discord actions ran. Background tool checks now report a provider limit and pause for a minute on that server. These small runs measure the whole workflow, including local rules and provider availability.

A separate three-scenario preview using `tokenrouter/deepseek/deepseek-v4.1-flash-1017-free` passed both moderation checks and the poll. The paired requests took 12.64 s, 14.92 s and 14.46 s respectively. The 1214 route failed all three checks on an earlier run. Route availability changes over time.

To repeat the extended integration check, set `KIKU_TEST_DEEPSEEK_ROUTE=oc/deepseek-v4.1-flash-free` and `KIKU_TEST_DEEPSEEK_EXTENDED=1` alongside `KIKU_TEST_SYNTHETIC_9ROUTER=1` for the Node test above. A missing requested route fails the check. The separate evaluation script keeps its own selection.

[Configure API models](STUDIO.md#api-models)
