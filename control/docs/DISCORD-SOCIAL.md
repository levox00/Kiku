# Relationships, gaming and events

**Reply language** defaults to **English** for each page on a new server. Choose **German** and save on any page that should use German for built-in replies. Custom lines are spoken as written.

Select your server in **Companion → Relationships** or **Discord → Gaming** and **Discord → Events**. Turn on the page and the features you want, then save. All start off. Everyone chooses their own participation separately.

Say **Kiku** before a command in a transcribed voice call, or start a message with an actual **@Kiku** mention. For example, say “Kiku, sozial an” and then “Kiku, nenn mich Pixel”. Commands work with the Chat page off. Messages and replies in Discord chat are visible to the channel. Spoken replies require a ready Cascade call.

## Relationships

[![Relationships on a synthetic server with preferred names, birthdays and return greetings enabled](../../docs/media/kiku-relationships.png)](../../docs/media/kiku-relationships.png)

Use `social on` or `sozial an` to create a profile on this server. Use `social off` or `sozial aus` to erase it and every group record involving you. This leaves your account friendship, personal banter setting, game diary and event preferences unchanged.

| What you want | Example commands |
|---|---|
| A preferred name for solo conversations | `call me Pixel`, `Nenn mich Pixel`, `forget nickname` |
| A birthday greeting in solo calls | `birthday 24.12`, `Geburtstag 24.12`, `birthday off` |
| Also allow group birthday greetings | `birthday share 24.12` or `Geburtstag teilen 24.12` |
| Recognize a recurring group | Each person uses `groups on` or `Gruppen an`. Any participant can use `groups off` to erase all their group records. |
| Save one private line in a solo call | `joke private Remember the blue umbrella` or `Insider privat Der blaue Schirm` |
| Save one shared line for this group | `joke share The blue umbrella` or `Insider teilen Der blaue Schirm` |
| Hear or erase a line | `recall joke`, `erzähl den Insider`, `forget joke`, `vergiss den Insider` |
| Adjust the solo reply tone for an hour | `mood tired`, `Stimmung müde`. Other choices include `happy`, `calm`, `low` and `stressed`. |
| Recognize simple first-person voice statements | `mood on` recognizes examples like “I am tired” and “Ich bin müde”. `mood off` stops recognition and clears the hint. |
| Request a gentle roast about yourself | `roast me` or `roaste mich`. Personal banter, friendship of at least 30, the configured threshold and the cooldown apply. |

Use voice for inside jokes. A new line replaces the old one. Shared jokes require the same set of people in the channel, each joined and opted in to groups. Another listener prevents playback. Group support remembers up to 128 recent combinations per server, counts each combination once per call and can indicate to Kiku when that group has met before. Joke text stays out of the social personality prompt and has no chat fallback.

## Gaming

[![Gaming with four game suggestions, a three-win challenge and optional image controls](../../docs/media/kiku-gaming.png)](../../docs/media/kiku-gaming.png)

For screenshot and game frame setup, see [Images and game frames](DISCORD-VISION.md).

Use `gaming on`, then `game Portal 2` or `ich spiele Portal 2`. Use `my game` to share the active title in the current conversation and `game off` to clear the manual title. `suggest a game` or `Spielvorschlag` picks from the configured list.

Optional Discord activity lookup needs the bot's Presence Intent, `KIKU_DISCORD_PRESENCES=1` at startup, the server's presence switch and your own `presence on`. When you ask, Kiku checks your current playing activity first and falls back to the manual title. `presence off` stops these lookups.

**Share a live game with the call.** After `Kiku gaming on`, say `Kiku share game on` or `Kiku Spiel teilen an`. This also enables personal presence lookups on that server. A listener can then ask “What’s Sam playing?” or “Was spielt Sam gerade?” in a Cascade call. Kiku checks a single visible, current Discord playing activity in the same room. Hidden activities, expired games, ambiguous names and missing permission cannot provide a reliable title. Manual titles stay out of these lookups.

Say `Kiku share game off` or `Kiku Spiel teilen aus` to stop sharing with the call. `Kiku presence off` also stops personal presence lookups. `Kiku gaming off` deletes the server gaming profile.

Use `win` or `loss` (`gewonnen` or `verloren`) once per match. `stats` shows totals and the current streak. `achievements` shows milestones such as the first win, three consecutive wins, ten rounds and completed challenges. `challenge` starts or checks an additional-wins target. Results are self-reported, with space for 32 titles per person per server. `reset stats` clears the current game's results and goals. `gaming off` deletes your diary and game preferences on this server.

## Events

[![Example Events settings with 90 seconds of quiet, a 20-minute cooldown and up to three lines per call](../../docs/media/kiku-events.png)](../../docs/media/kiku-events.png)

Each listener must join and use `events on` or `Events an`. Any participant can stop spontaneous lines with `pause events` or `Events pausieren`. Use `resume events` to participate again or `events off` to withdraw and delete this preference. `daily mood` or `Tagesstimmung` reveals Kiku’s optional tone for the UTC day.

Kiku checks roughly every 15 seconds for a quiet moment. Set the quiet time, server cooldown and maximum lines per call. Enable questions or mini events and write one line per entry, or leave a list blank for built-in choices. A listener change, an interruption or a low, stressed or tired mood can prevent playback. There is no public fallback.

For birthday or return greetings, enable both the corresponding memory in Relationships and the greeting in Events. Birthdays use day and month only and are checked in UTC. Return greetings use the last active voice time and are reserved for solo calls.

Profiles and counters live in the local SQLite database. Disabling a page keeps existing profiles. Deletion commands remain available. Mood hints and cooldowns expire in memory. Desktop activity rows show totals and availability. Automated tests use isolated SQLite stores, simulated Discord state and synthetic speech frames.
