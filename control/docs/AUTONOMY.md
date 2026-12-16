# Autonomy

Open **Companion → Autonomy**, choose the Discord server and switch on **Enable Autonomy**. The eight shortcuts move within a single draft. **Save** applies the whole page to that server. **Refresh** updates the pending count and activity. Autonomy starts off and keeps existing rules intact.

[![Autonomy on a demo server with automatic polls, contextual abuse detection in preview and a 15-second mute timer](../../docs/media/kiku-autonomy.png)](../../docs/media/kiku-autonomy.png)

## Conversation

**Group replies** works even with the optional Autonomy features off. In **Balanced**, an explicit call name or an open question invites a response. After Kiku starts speaking, that speaker can ask a follow-up for 20 seconds. During the first 10 seconds, a short statement from that speaker can also answer Kiku. A clear request to remember something can invite a reply without a call name. These rules never grant memory consent or create a memory on their own. A new speaker, another listener’s name or a change in the room clears the focus. An ambiguous “du” or “you” usually leaves Kiku listening. This is a short-lived rule per call. It does not train the model or authorize actions. **Every turn** bypasses the group filter. Laughter alone does not start a Cascade reply.

In Balanced mode, short English and German microphone checks and questions about the last speaker can get through even without a call name. Only when addressed still requires the name. For recognized checks, Discord Cascade can answer directly in English or German. Speaker attribution uses the previous finalized contribution in this room within 90 seconds. It can miss overlapping speech, and a room change clears the evidence.

“Kiko” is also recognized for conversation. Keep using “Kiku” or the configured server name for commands. Recognized German and English roster and game questions use current Discord data directly, including listeners outside the microphone selection. Kiku counts people when display names are ambiguous. A recent game question can establish a subject for “And Sam?” or “What is he playing?” in the same conversation. [Game sharing](DISCORD-SOCIAL.md#gaming) is a separate choice for each person.

For optional comments on ordinary remarks, enable Autonomy and try **Balanced** with a 35% chance of joining ordinary remarks and an eight-second gap. Kiku answers direct requests and recognizes some open questions. She skips remarks addressed to other listeners when she recognizes their Discord names. **Only when addressed** looks for Kiku or your extra call name. **Every turn** keeps the usual group behavior. The optional acknowledgement filter also works in solo calls.

These decisions use simple German and English speech patterns. Unusual names, interruptions and transcription errors can lead to missed or unwanted replies. The setting affects Cascade speech. Duplex models control their own replies. Listening without speaking still respects the usual transcript and memory settings. Voice commands and moderation run first.

## Conversation tools

After a pause, Kiku can consider a short exchange and choose one useful action or stay quiet. For example, one player prefers Minecraft and a second prefers Valorant. If the choice is still open, Kiku can propose a vote. Nobody has to say “poll”. This runs separately from spoken replies and Initiative.

1. Enable **Events** for the selected server. Everyone in the voice channel must participate with an active microphone and say “Kiku events on”. Use “Kiku pause events” or “Kiku events off” to stop participating.
2. In [AI Actions](DISCORD-ACTIONS.md), enable **Discord actions**, **Natural requests**, **Voice requests** and **Discord polls**. Set **Request access** for the people who may prompt an action. Both Kiku and the speaker need Send Polls in the voice channel chat.
3. In **Autonomy**, choose **Preview only** and **Cascade voice**. Save, discuss two concrete alternatives, leave a pause and choose **Refresh**. Check **Server activity → Conversation tools**. In preview this pass makes no Discord changes and awards no points. Existing direct commands, Events and exact moderation rules keep their own settings.
4. Choose **Suggest actions** to post confirmation cards. They expire one minute after the triggering remark. Choose **Automatic** and enable **Publish polls** to let Kiku post votes directly. All direct action switches start off.

For **Channel chat**, enable the Message Content intent and [Chat → Include ordinary messages](DISCORD.md#optional-discord-intents), then enable **Chat mentions** and **Natural requests** in AI Actions. Use a channel allowed by both pages. Each author opts in with an actual mention followed by `events on`. Chat context stays with one author in one channel. A direct mention uses the existing request flow.

### Direct actions

| Choice | What Kiku can do in Automatic mode |
| --- | --- |
| Publish polls | Use 2–10 options from the conversation. A generic question replaces generated wording that cannot be found in the discussion. |
| Create private rooms | Create a persistent private voice room for the speaker or current call. Nobody moves automatically. |
| Teams and move invitations | Post two teams or invite volunteers to move to configured destinations. Each person must opt in and the requester starts a move. |
| Play sounds | Choose a Soundboard slot with reaction phrases. Automatic reactions, chance, cooldown, permissions, friendship and banter still apply. |
| Suggest games | Speak a title from Gaming suggestions to a player who opted in to Gaming. |

An eligible AI Action without direct permission can still appear as a proposal. Joining a call from chat, personal reminders, cosmetic roles, temporary nicknames and roulette always require confirmation. Directly addressed commands keep their existing behavior. The planner cannot change settings, enroll people, inspect screens or access private memories. Sounds and games are voice only. After a successful automatic AI Action, Cascade can use a brief result such as “poll posted” for up to one minute in the same call.

### Model and privacy

The configured text dialogue endpoint must support structured JSON. It can be external. The planner sends recent remarks, temporary speaker numbers, available actions, a friendship category, banter eligibility and an optional mood cue. It uses no private Brain history. The extra buffer holds 1–8 short remarks for up to a minute, at most 320 characters each and 900 total. Existing transcript, Brain and provider retention settings are separate. A posted card or poll is visible in the channel.

Adjust the pause, minimum interval and limits per call or ten minutes of chat. The defaults are four seconds, one minute and four choices. Voice activity, consent changes and settings changes can interrupt a pending decision. A busy model, unsupported audio-only mode, missing permissions or a mistaken interpretation may cause an action to be skipped. Models can also make unwanted choices. Start with preview and use confirmations when mistakes matter.

## Context moderation

Enable the relevant [Moderation rules](UI.md#voice-moderation) and **Cascade voice**. **Recognize targeted abuse** can flag Serious. **Recognize playful challenges** can flag Funny when the speaker invites it and friendship and banter allow it. Exact matches take priority. A second check sees only the latest utterance and must return matching evidence. This reduces mistakes but cannot reliably distinguish every insult, joke or quotation.

Only **Automatic** with **Apply context matches** and live moderation can affect a speaker. The rule selects the action or advances Serious by one point. The Discord microphone identifies the speaker. Safety review, channel limits, cooldowns and role protections still apply. Context mutes, deafens and moves require matching recovery timers. Timeouts and disconnects require **Allow disconnects and timeouts**. Context decisions that would kick or ban are always held for review without execution. Check the activity result and review manually if needed.

## Initiative

1. Enable [Events](DISCORD-SOCIAL.md#events) on the same server. Every listener needs to join the call and say **Kiku events on**. **Kiku pause events** pauses participation and **Kiku events off** withdraws consent.
2. In **Autonomy**, enable **Start conversations**. Adjust silence, interval, frequency and spontaneity. Events and Initiative share the longer wait times and the smaller per-call limit. Existing Events greetings and prompts remain separate choices.
3. For a first test, set both silence values to 15 seconds, set spontaneity to 100% and enter one short starter. After a normal remark, leave a pause. New speech, an audience change or missing consent cancels the planned contribution.

In a group, an audible reply about the roster or a recognized person’s game can lead to one short follow-up after the pause. For example, “Spielt ihr gerade zusammen oder jeder für sich?” The follow-up uses a local phrase in the reply language. It expires after two minutes or on new speech and shares the normal chance, quiet time, cooldown and call cap. It does not send game titles to a separate model request.

Kiku considers the latest eligible remark once. It is held temporarily in memory. An inside joke, if eligible, takes priority over a supplied starter. With an empty starter list, Kiku can send up to 320 characters of the remark to the configured text dialogue endpoint, including an external endpoint if selected. This separate request uses no Brain history and cannot execute commands. Busy or unsupported text models can skip a turn. Audio-only SOV-Omni needs supplied lines or a saved joke for this feature.

## Personality and social behavior

**Companion style** guides opinions, reply length and follow-up questions. The dialogue model determines the final wording. **Social behavior** controls teasing, a minimum friendship of 30–100, mood cues and optional callbacks. Friendship and the banter preference follow the Discord account across this installation. Serious topics and personal opt-outs take priority.

For callbacks enable **Recall inside jokes**, Initiative and [Relationships](DISCORD-SOCIAL.md#relationships) with jokes. Use a joke explicitly saved for this person or the exact opted-in group. Group callbacks also require group memory and group consent. Every listener must meet the friendship requirement and allow banter. Kiku can play a saved joke once per call. Private jokes never become group prompts.

## Moderation recovery

Select **Funny only**, **Serious only** or **Funny and Serious**. Enable the timers you need, set each duration from 5 seconds to 24 hours and save. Start with **Funny only**. A typical setup uses 15 seconds for a mute and 30 seconds for a move. The duration is fixed when the action succeeds.

- Set up the original actions under [Moderation → Rules](UI.md#voice-moderation). Preview creates no timers. Only new live server mutes, server deafens and moves qualify, including eligible points steps. The server settings determine timing and eligible actions.
- The bot can recover independently of the call. A return does not restart a call or reattach a microphone. Self-mute and self-deafen stay under the member’s control. Disconnects, Discord timeouts, kicks and bans are outside this feature.
- The bot verifies the same member, session and expected voice state. A leave, new session, manual reversal or other channel change cancels the job. The original room must exist, have space and allow access. Role protections and bot permissions are checked again.
- After a restart or missed gateway history, **Resume after restart** requires **View Audit Log** and a matching action by this bot. Discord can [merge move records](https://docs.discord.com/developers/resources/audit-log#audit-log-entry-merging). Merged, missing or ambiguous evidence cannot authorize a return. Jobs more than five minutes overdue expire.
- Check **Server activity** and Discord if a return is skipped or fails. Switching off Autonomy, disabling an action timer or narrowing the eligible rules cancels affected pending jobs and leaves the current Discord state in place. A staff member may need to clear a restriction manually.

Pending jobs are stored in the local SQLite database with bot, server, member and channel IDs, action, previous flags, a hash of the voice session, a random audit reference and timing data. The job contains no recording or transcript. Completed and cancelled jobs are removed. A Discord write and a local database update cannot be atomic. If the bot stops during a write, verify the member’s status manually.

## Verification

The native Windows preview uses synthetic server data. Tests exercised the Rust controls and keyboard navigation, simulated Discord roles, voice changes and audit logs, restart recovery, opt-outs, model requests and interruptions. An isolated CPU run with Qwen3 0.6B and synthetic final transcripts covered seven cases including multi-turn votes, a room suggestion and silence. Discord writes were simulated. No live speech recognition or moderation was tested for this update.
