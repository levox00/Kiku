# Discord integrations

New settings use English examples and defaults. **Relationships**, **Gaming** and **Events** each have a **Reply language** selector. You can still issue German commands. Add your own phrases in **Moderation → Rules** and **Soundboard** for the words you want Kiku to recognize. Updating preserves saved phrases, names, reminders and language choices.

Start with [Connect Discord](UI.md#connect-discord) in `KIKU-CONTROL.cmd`. **Settings → Connection** manages the bot token, server for slash commands and startup preference. Integration pages, including **Moderation**, remain in the sidebar.

Studio reads `DISCORD_TOKEN`, `DISCORD_GUILD_ID` and `KIKU_DISCORD_AUTOSTART` from the local `.env`. Existing configurations default to automatic startup. When only the token is present, Studio checks for a single server and saves its ID. If you have multiple servers, select one by ID in setup. Turn off **Start with Studio** or set `KIKU_DISCORD_AUTOSTART=0` to skip automatic startup and the prompt. Standalone `START.cmd` requires both the token and server ID. Use it for custom `BOT_ENTRY` scripts. Studio leaves startup to the operator when a custom control bridge is configured.

Open a page in the Studio sidebar, choose the server, enable the options you want and click **Save**. The seven new pages start off. Existing [voice rules](UI.md#voice-moderation), points, account friendships and banter preferences carry over.

**Try a poll first.** Open **Discord → AI Actions**, turn on **Discord actions**, **Chat mentions** and **Discord polls**. Choose a test channel and who can ask. The default is the operators in `DISCORD_OPERATOR_IDS`. Grant Kiku View Channel, Send Messages and Send Polls there. With Send Polls yourself, type `@Kiku Poll What should we play? | Minecraft | Valorant`. Select Kiku's actual mention from Discord. Check the question and answers, then choose **Confirm** or **Cancel** within 90 seconds.

| Where | What to try |
| --- | --- |
| [Chat](#chat-and-recaps) | Ask for a short reply, a recap or a readout in the current call |
| [AI Actions](DISCORD-ACTIONS.md) | [Invite Kiku into your call](DISCORD-ACTIONS.md#join-call), create a private room, split teams, move volunteers, set a reminder, request a cosmetic role or change your own nickname temporarily |
| [Companion → Autonomy](AUTONOMY.md) | Set when Kiku joins in, enable [conversation tools](AUTONOMY.md#conversation-tools), adjust spoken style and configure automatic recovery for voice rules |
| [Companion → Relationships](DISCORD-SOCIAL.md#relationships) | `Kiku sozial an`, then `Kiku nenn mich Pixel` in voice |
| [Gaming](DISCORD-SOCIAL.md#gaming) | `Kiku gaming an`, `Kiku ich spiele Portal 2`, `Kiku gewonnen` and `Kiku Statistik` |
| [Gaming → Images and game frames](DISCORD-VISION.md) | Send an attachment with `@Kiku schau mal` or request your own exported game frame as an operator |
| [Events](DISCORD-SOCIAL.md#events) | Everyone joins and uses `Kiku Events an`. Try a conversation starter after a quiet spell. |
| [Soundboard](DISCORD-SOUNDBOARD.md) | Assign a sound and say `Kiku Sound Applaus` with the matching request name |
| [Moderation → Safety](#voice-safety) | Preview repeated speech, loud audio and possible interruptions, or hold Serious matches for review |

For flexible wording, enable [Natural requests](DISCORD-ACTIONS.md#natural-requests) and the specific actions you want to allow. You can leave both fallback lists blank and include choices in the message.

## Startup troubleshooting

On v0.15.0 and v0.16.0 the bot may stop before login with `ReferenceError: existingTts is not defined`. The host tried to register local speech voices before it had built the list. Finish any calls, close Studio, update to v0.16.1 or later and run `KIKU-CONTROL.cmd` again. Keep your saved Discord token and model files.

The regression test runs the host with a temporary profile and simulates login. A separate live check started the fixed host manually, connected to Discord and verified voice playback through the call metrics.

## Requests and settings

[Conversation tools](AUTONOMY.md#conversation-tools) is optional. With Events consent, this separate mode can consider ordinary speech or unmentioned messages and choose an enabled action. Channel chat needs access through both Chat and AI Actions. The following instructions cover direct requests.

- **Chat** uses a leading mention in a normal server text channel or a voice channel's text chat. Threads, incoming DMs, bots and webhooks are ignored. Anyone who can read the channel can see the request and its replies. Kiku suppresses notification mentions in integration replies. The existing **Warn in voice chat** moderation action deliberately pings the speaker.
- **Voice** uses a final transcript from a participating microphone. Say “Kiku” at the beginning, for example “Kiku, mach zwei Teams”. Speech recognition can make mistakes. Check the confirmation card in the same voice channel's chat. Generated text cannot trigger an action. Speaker identity comes from the Discord stream. Voice requests in Duplex require transcription. The Duplex model can still hear and react to the audio directly.
- **Independent switches** let AI Actions, Gaming, Relationships, Events or Soundboard work while Chat is off. The Chat channel selection controls only Chat. AI Actions, image requests and moderation have their own channel controls. The other social commands work across text and voice channels on their enabled server. The existing slash commands stay on the configured command server.
- **Save** writes just the selected page and server. Navigate between pages to keep editing. **Refresh** loads current activity, channels, roles and sounds. If another Studio window saved the same page, review your changes before choosing **Discard draft**. Closing Studio loses unsaved edits.
- **Models** must have a text dialogue model loaded for AI replies, recaps and optional poll option extraction. Requests go to the configured dialogue endpoint, normally local. Check any external endpoint's privacy settings before enabling these features. No private Brain history is included. Kiku prioritizes the call and can decline busy requests. Spoken integration replies require an available Cascade call and TTS voice. Soundboard uses Discord audio directly.

### Optional Discord intents

Leave both flags off to start. Discord makes direct bot mentions available without Message Content. For either optional capability, first enable its privileged intent in the [Discord Developer Portal](https://discord.com/developers/applications), set the corresponding line in your private `.env` and restart the bot. See [Discord Gateway intents](https://docs.discord.com/developers/events/gateway#message-content-intent).

| In Studio | Discord intent | Local flag |
| --- | --- | --- |
| Chat → Include ordinary messages | Message Content | `KIKU_DISCORD_CONTENT=1` |
| Gaming → Read Discord game activity | Presence | `KIKU_DISCORD_PRESENCES=1` |

Enabling a privileged intent changes which events Discord sends to the bot across its servers. Kiku still checks the server feature switches. Game activity also requires the person's `gaming on` and `presence on`. If Discord rejects an intent, return the corresponding flag to `0` and restart. You can always set a game manually.

## Server profile

Open [Personality → Server profile](UI.md#server-profile) for a nickname, picture and conversation name specific to one server. Grant the bot **Change Nickname** there to edit its nickname. If Discord declines an edit, check the bot’s server permissions and refresh the profile. Wait before retrying a rate-limited edit.

**Use Discord name in conversations** starts off. Turning it on follows the bot’s current server nickname and falls back to its Discord display name. Changes made in Discord are reflected after Kiku receives the update. A missing or unsuitable name falls back to the character settings. The switch is stored locally for this bot and server. Discord stores the nickname and picture.

## Chat and recaps

Choose **Where to respond**, edit the reply style and set the per-person cooldown. For reactions, give Kiku Read Message History and Add Reactions. The emoji rules recognize a small list of words for wins, laughter or sadness. **Include ordinary messages** adds reactions and eligible recap entries without a mention. AI replies still require a direct mention.

| Command after mentioning Kiku | Result |
| --- | --- |
| `Wie geht es dir?` or `How are you?` | A single AI reply with the configured style |
| `lies vor Wir starten gleich` or `read aloud Starting soon` | Speak a short message from the same voice chat. The author must be sharing a microphone with Kiku. |
| `recap an` or `recap on` | Opt into a temporary buffer for this channel and format |
| `Zusammenfassung` or `summary` | Summarize the available contributions |
| `Entscheidungen` or `decisions` | Extract agreements and open questions |
| `Was hab ich verpasst?` or `catch up` | Summarize entries since your last contribution or successful recap |
| `recap aus` or `recap off` | Withdraw and clear the shared buffer |

Text and speech use **separate consent**. In text, each author opts in individually. To try it without privileged intents, use a bot mention on each contribution. In voice, everyone present must join and say “Kiku recap on”. A listener or microphone change clears the voice buffer. Spoken recaps stay in the call. Text recaps return to the same channel.

The default is 15 minutes and 30 entries per channel and format. The configurable limits are 1–60 minutes and 3–80 entries of up to 400 characters. Only new contributions count. Recognized integration commands stay out of the buffer. Edits and deletions observed by the bot remove the affected text entry. Withdrawal, changing Chat settings or restarting clears the relevant buffer. Prior Discord messages, model service logs and separate automatic voice memory have their own lifetimes. Summaries can miss or misinterpret what was said.

[![Chat configured for one channel with text recaps enabled and spoken recaps disabled](../../docs/media/kiku-chat.png)](../../docs/media/kiku-chat.png)

## Voice safety

Select the server under **Moderation → Rules** and choose [Check permissions](UI.md#actions-and-permissions). The report covers the bot's permissions for voice actions and point steps. The channel restrictions and review choices on **Safety** still apply independently.

**Rules → Preview only** simulates phrase rules and points. **Safety → Preview signals only** separately controls the three conflict detectors. Keep both previews on when testing. The channel limits on Safety immediately apply to Rules when saved with Safety enabled. Switching Safety off restores server-wide Rules. Check the two pages together before enabling live penalties.

1. Choose one voice channel or all channels independently for Serious and Funny. Optionally choose an exempt channel. The Serious scope also covers conflict signals. **Announce Studio joins** posts a call and privacy notice to voice chat before connecting from the desktop. With this enabled, Kiku needs Send Messages there.
2. **Hold Serious matches** can leave all matches for human review, hold likely quotes or jokes, or also hold matches from friends with banter enabled at a chosen score. Markers include quotation marks, “sagte”, “nur Spaß” and “just kidding”. These are estimates. Check **Refresh**, the optional local history or a private staff channel. A held live match skips the action and adds no points. No deferred punishment runs. Staff can follow up manually in Discord. Rules preview still shows the simulated escalation.
3. Enable **Repeated phrases**, **Sustained loud audio** or **Repeated interruptions** separately. Adjust repetition count, volume, duration, time window and cooldown. Signals use a hash of the normalized phrase or recent microphone levels and timings. They are checked on a final transcript when no phrase rule matched. Music, microphone gain, echo and ordinary overlap can cause false positives.
4. Choose **Record only**, **Ping and warn in voice chat** or **Calm spoken reminder**. The latter can be skipped if Kiku stays busy or someone speaks. Live signals use the same membership and protected-role checks as Rules. They never add points, issue timeouts or remove members.
5. Optional **Local history** keeps up to 200 live outcomes per server with time, speaker ID and result, without the spoken words. Studio shows the latest 50. Set 1–90 days of retention, checked on startup, periodically and on refresh. Save with Local history off to clear it. A **Staff log** requires an explicit View Channel denial for `@everyone` and permission for Kiku to send. Verify every role and member with channel access yourself. Staff messages identify the speaker without pinging. Discord keeps its own history.

[![Safety settings with the quote review option, repeated phrases and loud audio in preview, and local history off](../../docs/media/kiku-safety.png)](../../docs/media/kiku-safety.png)

## Data and verification

Settings, optional profiles, shared jokes, match totals, scheduled actions and optional history live in the local Studio SQLite database. Protect the data folder and backups. Account friendship and the banter preference follow the Discord user across servers on the same Kiku installation. Other integration preferences and entries stay on their original server. See [social deletion commands](DISCORD-SOCIAL.md) and [scheduled work](DISCORD-ACTIONS.md#scheduled-work).

The screenshots show the native Windows build with synthetic servers and example settings. The desktop save path was exercised against the loopback bridge and an isolated SQLite store. Tests used simulated Discord state and HTTP, model responses and synthetic audio. No real server, live model, game capture or audible Discord playback was used for this update.
