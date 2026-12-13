# Discord soundboard

On the server’s **Soundboard** page, turn on Soundboard, choose **Chat requests**, **Voice requests** or **React to speech**, and select a sound in at least one of the three slots. All switches and slots start off. Each active slot needs a unique request name. Kiku uses Discord’s native soundboard with available sounds from this server or Discord’s defaults. If a sound was added or removed, refresh after a minute so Kiku can reload the list.

The initial request names are **Applause**, **Victory** and **Oops**. For a slot named **Applause**, mention Kiku in the current voice channel’s chat with `@Kiku sound Applause` or say “Kiku, play sound Applause.” Voice requests and reactions require final speech recognition.

Both Kiku and the speaker must be in the same ready call. The speaker must share their microphone with Kiku. Both need View Channel, Connect, Speak and Use Soundboard. Muted, deafened or suppressed participants cannot trigger playback. A shared server cooldown of 30 seconds by default covers requests and automatic reactions.

**React to speech** uses comma-separated phrases in ordinary conversation, such as “gut gemacht, well done”. Whole words must match. The first matching slot wins. Leave the phrases blank to keep a slot request-only. By default Kiku reacts with a 25% chance from friendship 30 onward. Adjust the chance and minimum friendship on the page. A personal banter opt-out prevents automatic reactions. Kiku skips speech flagged by Serious moderation.

[![Example Soundboard settings with Quack in the first slot and automatic reactions disabled](../../docs/media/kiku-soundboard.png)](../../docs/media/kiku-soundboard.png)

See [Discord’s soundboard permissions](https://docs.discord.com/developers/resources/soundboard#send-soundboard-sound). The isolated tests in `test/integration-soundboard.test.js` simulate Discord discovery and playback with discord.js. No live call or audible playback was tested.
