# Autonomy

Open **Companion → Autonomy**, choose the Discord server and switch on **Enable Autonomy**. The five shortcuts move within a single draft. **Save** applies the whole page to that server. **Refresh** updates the pending count and activity. Autonomy starts off and keeps existing rules intact.

[![Autonomy on a demo server with balanced group replies, conversation starters, social preferences and separate recovery timers](../../docs/media/kiku-autonomy.png)](../../docs/media/kiku-autonomy.png)

## Conversation

For a quieter group call, try **Balanced** with a 35% chance of joining ordinary remarks and an eight-second gap. Kiku answers direct requests and recognizes some open questions. She skips remarks addressed to other listeners when she recognizes their Discord names. **Only when addressed** looks for Kiku or your extra call name. **Every turn** keeps the usual group behavior. The optional acknowledgement filter also works in solo calls.

These decisions use simple German and English speech patterns. Unusual names, interruptions and transcription errors can lead to missed or unwanted replies. The setting affects Cascade speech. Duplex models control their own replies. Listening without speaking still respects the usual transcript and memory settings. Voice commands and moderation run first.

## Initiative

1. Enable [Events](DISCORD-SOCIAL.md#events) on the same server. Every listener needs to join the call and say **Kiku events on**. **Kiku pause events** pauses participation and **Kiku events off** withdraws consent.
2. In **Autonomy**, enable **Start conversations**. Adjust silence, interval, frequency and spontaneity. Events and Initiative share the longer wait times and the smaller per-call limit. Existing Events greetings and prompts remain separate choices.
3. For a first test, set both silence values to 15 seconds, set spontaneity to 100% and enter one short starter. After a normal remark, leave a pause. New speech, an audience change or missing consent cancels the planned contribution.

Kiku considers the latest eligible remark once. It is held temporarily in memory. An inside joke, if eligible, takes priority over a supplied starter. With an empty starter list, Kiku can send up to 320 characters of the remark to the configured text dialogue endpoint, including an external endpoint if selected. This separate request uses no Brain history and cannot execute commands. Busy or unsupported text models can skip a turn. Audio-only SOV-Omni needs supplied lines or a saved joke for this feature.

## Personality and social behavior

**Companion style** guides opinions, reply length and follow-up questions. The dialogue model determines the final wording. **Social behavior** controls teasing, a minimum friendship of 30–100, mood cues and optional callbacks. Friendship and the banter preference follow the Discord account across this installation. Serious topics and personal opt-outs take priority.

For callbacks enable **Recall inside jokes**, Initiative and [Relationships](DISCORD-SOCIAL.md#relationships) with jokes. Use a joke explicitly saved for this person or the exact opted-in group. Group callbacks also require group memory and group consent. Every listener must meet the friendship requirement and allow banter. Kiku can play a saved joke once per call. Private jokes never become group prompts.

## Moderation recovery

Select **Funny only**, **Serious only** or **Funny and Serious**. Enable the timers you need, set each duration from 5 seconds to 24 hours and save. Start with **Funny only**. A typical setup uses 15 seconds for a mute and 30 seconds for a move. The duration is fixed when the action succeeds.

- Set up the original actions under [Moderation → Rules](UI.md#voice-moderation). Preview creates no timers. Only new live server mutes, server deafens and moves qualify, including eligible points steps. The language model has no authority over these actions.
- The bot can recover independently of the call. A return does not restart a call or reattach a microphone. Self-mute and self-deafen stay under the member’s control. Disconnects, Discord timeouts, kicks and bans are outside this feature.
- The bot verifies the same member, session and expected voice state. A leave, new session, manual reversal or other channel change cancels the job. The original room must exist, have space and allow access. Role protections and bot permissions are checked again.
- After a restart or missed gateway history, **Resume after restart** requires **View Audit Log** and a matching action by this bot. Discord can [merge move records](https://docs.discord.com/developers/resources/audit-log#audit-log-entry-merging). Merged, missing or ambiguous evidence cannot authorize a return. Jobs more than five minutes overdue expire.
- Check **Server activity** and Discord if a return is skipped or fails. Switching off Autonomy, disabling an action timer or narrowing the eligible rules cancels affected pending jobs and leaves the current Discord state in place. A staff member may need to clear a restriction manually.

Pending jobs are stored in the local SQLite database with bot, server, member and channel IDs, action, previous flags, a hash of the voice session, a random audit reference and timing data. The job contains no recording or transcript. Completed and cancelled jobs are removed. A Discord write and a local database update cannot be atomic. If the bot stops during a write, verify the member’s status manually.

## Verification

The native Windows preview uses synthetic server data. Tests exercised the Rust controls and keyboard navigation, simulated Discord roles, voice changes and audit logs, restart recovery, opt-outs, model requests and interruptions. No live Discord users were moderated and no real voice model was evaluated for this update.
