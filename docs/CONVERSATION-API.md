# Conversation API checks

These checks use the same chat-completion adapter as Kiku's Cascade and Discord integrations. They never need a personal Brain database or a connected Discord bot.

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

[Configure Conversation API](STUDIO.md#conversation-api)
