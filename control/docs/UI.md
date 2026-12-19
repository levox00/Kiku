# Kiku desktop interface

With a registered local runner, **Voices → Lab voices** opens [experimental voice cards and presets](MODELS.md#kiku-lab). **Models → Lab builds** lists text experiments and the archive. Use **Add reference audio** on a compatible build to save and preview a local recording. Use **Live voices** to return to the active voice. A red text warning marks unfinished builds. Settings persist per Windows account. On compatible voices, **Use** saves the preset or recording for Discord and microphone Cascade calls. **Active** confirms the selection. **Overview → Voice** shows the current voice. Use **Saved references → Edit** to correct the transcript or name, and **Save & use** to activate the result. Choose a different voice under **Live voices** to switch back.

The native Rust app uses Rune and wgpu, a native implementation of WebGPU. WGSL shaders draw the background, navigation highlight, buttons, menus, graph markers and color picker. Open it with `KIKU-CONTROL.cmd` after building the controller.

For design decisions and review criteria, see the [UI hierarchy and recognition guidelines](UI_HIERARCHY.md) (German).

On Windows the top-right controls keep their native minimize, maximize, restore and close actions. The close button has a red background. Checkmarks on model cards indicate the selected edition, even if its weights are unloaded.

## Windows taskbar

<img src="../../docs/media/kiku-windows-icon.png" alt="Kiku Studio window icon with the white Kiku mark on a graphite tile" width="64" height="64">

The Windows app is **Kiku Studio**. The build embeds its icon and release version in `control\target\debug\kiku-studio.exe`. Both the window and the taskbar use the embedded icon. Building requires the Windows SDK resource compiler included with the Visual Studio C++ desktop workload.

After upgrading, finish any active call, close the old window and run `KIKU-CONTROL.cmd`. If a pinned shortcut still points to `haru-control.exe`, unpin it and pin the new running window. The icon above was read from the large window icon of a Windows build running the demo scene.

## Studio updates

After installation, search for **Kiku Studio** in Windows Start. The shortcut and `KIKU-CONTROL.cmd` open the same executable. To register an existing installation or repair a shortcut after moving the folder, run `powershell -NoProfile -ExecutionPolicy Bypass -File .\setup\start-menu.ps1` from the Kiku folder. The shortcut belongs to your Windows account.

Studio checks the [latest stable GitHub release](https://github.com/levox00/Kiku/releases/latest) on launch and every hour. A check sends a public request to GitHub without your bot credentials. Failed background checks stay quiet. Open **Settings → Runtime → Studio updates** to check manually or return to a hidden update.

![Example update dialog showing the installed and available versions, release notes, Later and Update now](../../docs/media/kiku-studio-update.png)

1. Read the release notes or select **Later** to dismiss that version for this session. Calls and active model operations take priority.
2. **Update now** downloads the Windows installer and verifies the size and SHA-256 digest published by GitHub. **Hide** lets you keep working. Developer checkouts instead build the release tag in a separate folder using Git, Rust, the Windows SDK, C++ tools, Node.js and npm.
3. Save your work and choose **Restart and install**. Studio asks its own idle host to stop. If you started a bot separately, stop it first. The updater waits for Studio to exit, switches the installation and reopens it. Closing Studio without confirming discards the prepared build.

Only updates from a developer checkout require a clean Git working tree on `main` that can advance to the release without merging local changes. Keep local edits on another branch. The updater preserves local configuration, model files and memories. Follow any additional migration instructions in the release notes.

The preview uses synthetic version data. A separate Windows checkout tested the real GitHub fetch, dependency installation, Cargo build and switch from v0.26.0 to v0.27.0.

## Connect Discord

After [installation and build](../../README.md#getting-started), open `KIKU-CONTROL.cmd`. Without a token, Studio defaults to **Local microphone**. With a saved token and automatic startup enabled, Studio starts the bundled bot in the background.

![Connect Discord with a masked token field, optional server ID, Use microphone and Save and connect](../../docs/media/kiku-discord-setup.png)

1. Invite the bot to your server and paste the token from your application's **Bot** page. Studio keeps the field masked. Use the clear button to erase an unsaved entry.
2. Leave **Server ID** blank when the bot belongs to one server. For multiple servers, enable Developer Mode in Discord, right-click the server for slash commands and choose **Copy Server ID**.
3. Choose **Save and connect**. Kiku verifies the token and server with Discord before it writes the local `.env`. A failed check leaves the previous file intact. This file contains the token in plain text. Keep it private.

### Local microphone

Choose **Use microphone** or press **Esc** to clear your draft and skip bot setup on future launches. Open **Workspace → Call** or click the mode button in the title bar. Choose a microphone and playback device, then select **Start conversation**. Studio remembers both. During the call, check the input and output levels and the recognition status. Use **Leave call** to stop capture before switching modes. See the [local call guide](../../docs/STUDIO.md#local-microphone) for provider and output settings.

![Local microphone mode with System default selected and capture off](../../docs/media/kiku-local-call.png)

Under **Settings → Connection → Target user**, enter your own Discord ID to associate local calls with your profile or clear it for a private profile. Changes apply at the next call. **Local microphone memory** controls private profiles. Server profiles keep their personal Discord setting.

The Windows build enumerated real input devices. The host and audio tests used synthetic input and simulated inference. No live microphone conversation was recorded or tested.

### Settings → Connection → Discord bot

![Demo Connection settings showing Listen to everyone and the Brain opt-out command](../../docs/media/kiku-discord-connection.png)

In group calls, **Listen to everyone** automatically connects eligible microphones. Tell everyone first. Guests can opt out with `/leave` or rejoin with `/join`. Turn it off to use the listening list and manual guest joins. Choose Parakeet for multiple microphones. Brain stores eligible transcripts by default for new Discord participants and previously unconfigured guests. Check `/callstatus` or use `/callstatus memory:false` to stop saving yours on this server. The [group call profile guide](../../docs/STUDIO.md#group-call-profiles) explains what appears in Brain.

- **Start with Studio** defaults to on. Switching it off also disables the startup prompt. Use **Start bot** for a single session. Changing this preference leaves the current session alone.
- **Edit setup** leaves the saved token hidden. Keep the field blank to reuse it. While connected, **Save for next start** applies the changes on the next launch.
- **Online** means the gateway is connected and commands have registered. A startup notice links to the current step or a specific error. For detailed diagnostics, run `START.cmd` separately.
- **Stop bot** is available for the Studio window that started it. Finish any call or model job first. Closing the owner window stops an idle bot and lets active work finish before shutdown. A bot started separately with `START.cmd` stays running when Studio closes.

These are native Windows previews with synthetic data. Automated checks used isolated configuration files, a simulated Discord API and gateway, and a Windows launcher with simulated GPU detection. They did not log in to Discord or place a live call.

## Kiku Waifu

Open **Companion → Kiku Waifu** to start a local avatar and choose its framing.
Once linked, the same ∞ icon in Overview takes you to the avatar tab. Click the
live avatar in Overview or Call to open Kiku Waifu. A camera icon in
the sidebar indicates active local output. [Setup and controls](KIKU_WAIFU.md)

**Auto call view** is on by default. Change it here or under **Settings → Appearance**. Once a call connects and the viewer supplies a visible frame, the large preview appears inside **Kiku Waifu**. If another tab is open, it stays active. The sidebar, window controls and **Leave call** remain available.

The preview has an opaque graphite background. Its lighting follows the interface tint and the fine lines at the sides respond to the pointer. Turning off **Idle animations** or enabling reduced motion keeps the background still. The avatar continues to move independently.

The preview shows call time, speaking activity when available and a camera icon during active output. Use the bottom bar to change framing or select **Controls**. **Esc** also returns to the avatar controls without leaving the call. [Call view details](KIKU_WAIFU.md#call-view)

## Appearance

Open **Settings → Appearance**. Drag across the hue strip, then use the large field to change saturation horizontally and brightness vertically. The interface previews changes while dragging and saves them on release. Hover over one of the seven swatches to preview its tint across the interface. The ring and hex field keep showing your current selection. Click to apply the preview or move away to cancel it. For an exact color, enter six hexadecimal digits with or without a leading `#` and press **Enter** or **Apply**.

Kiku stores the chosen color in `%LOCALAPPDATA%\Kiku\tint.txt` for the current Windows user. **Reset** restores the white accent (`#FFFFFF`) on black. A missing or invalid preference uses that default. An existing custom color stays selected across updates. The swatch and hex field retain the exact selection. Kiku lightens very dark accents for contrast.

The tint affects the logo, navigation, switches, VRAM meter, background, AI node and graph links. White and gray tints keep the graph markers monochrome. Pictures retain their own colors. A colored tint gives each person and their linked memories a shared hue. Items in review use hollow markers, white in monochrome and amber in color.

Sidebars, cards and toolbars share a fine-grained WGSL texture. The navigation and inspector reflect light along opposite edges. The picker swatches still show the exact colors.

### Mouse interaction

In **Overview**, **Call** or **Settings → Appearance**, drag an empty part of the wave banner. The waves follow the mouse and spring back on release. Clicking sends a short ripple across the background and nearby surfaces. A soft highlight follows the pointer across the edges of nearby cards, toolbars and sidebars. Navigation labels brighten in place. A vertical line marks the current page.

In **Brain**, the background grid bends near the mouse and nearby memory points brighten. A short trail follows faster movements and settles when the mouse stops. The light fades when the pointer leaves the window. Only the background distorts, so picking, dragging and zooming still use the original graph coordinates.

[![A lavender trail crosses the upper left of the Brain grid near the background waves in demo mode](../../docs/media/kiku-mouse.png)](../../docs/media/kiku-mouse.png)

**Idle animations** controls the flowing lines, banner pull, ripples, sidebar reflections, navigation highlight and rotating AI ring. Turning it off keeps the surface texture, color previews, graph navigation and selection available. The setting is saved in `%LOCALAPPDATA%\Kiku\motion.txt`. Windows reduced motion also stops these effects. In Brain, **Reduced motion** and pause stop the decorative movement independently. The ring is decorative and does not indicate new activity.

## Settings

| Section | Controls |
| --- | --- |
| Appearance | Idle animations, Auto call view and interface tint |
| Connection | Target user, Discord bot setup and startup, bridge information, refresh and listening permissions |
| Voice | Active voice, full-duplex memory transcription and voice presets |
| API keys | Speech provider credentials and the shared OpenRouter key |
| Runtime | Dialog runtime, GPU headroom, idle limits and reported settings |
| Debug | [Discord voice traces](../../docs/STUDIO.md#channel-debugging), speaker participation, recent events and deletion |

## Discord features

Open [Discord integrations](DISCORD.md) for channel selection, AI replies, opt-in recaps, roles and confirmation buttons, gaming, soundboard and events. Configure optional social details in **Companion → Relationships**. Choose a server on each page. **Save** applies to the selected page, and **Refresh** keeps other drafts. A changed revision requires you to review the draft before reloading.

### API models

**Test latency** runs the current provider's filtered list, including matches beyond the visible rows. Check the count and possible charges. Use **Stop test** to cancel. Studio shows the fastest valid total time, first text and individual failures. Select a result and apply it to the desired tasks separately. [Measurement details](../../docs/STUDIO.md#api-models).

Open **Models → By task** and pick a task before opening **API models** to preselect that task. From the overview all switches start off. Choose 9Router, OpenRouter or [OpenCode](../../docs/STUDIO.md#opencode), search the catalog, and review the draft under **Selected**. **Thinking** shows the controls reported for the selected route. Choose **Auto**, **Off** where available, or **On** to reveal **Strength**. See the [setup and data sharing guide](../../docs/STUDIO.md#api-models).

### Persona prompt

The status line identifies the active character. With a configured Discord server and target user, **Description** and **More character fields** edit the active `/character` card. The prompt edits **Traits** under `/personality`. Changes from Discord appear on refresh. If a save conflicts, copy any text you want to keep, choose **Discard edits** and review the current profile. Without a linked identity Studio shows **Local**.

**Personality → Character** starts with a [plain-text prompt](../../docs/STUDIO.md#persona-prompt). **Improve prompt** shows the selected conversation model alongside the action. With a provider selected, the editor explains what will leave the computer before you click. A separate suggestion appears below the original draft. **Use suggestion** changes the editor, **Discard** dismisses the suggestion and **Save personality** writes the profile. A missing model warning points to **Models → Conversation**. Manual editing stays available. A late reply cannot replace a changed draft.

### Server profile

Open **Personality → Server profile** and choose a Discord server. The two names above the editor show the current Discord name and the name Kiku uses in conversations. Set the default name under **Character**.

1. Enter a **Server nickname** of up to 32 characters. **Reset nickname** clears it and restores the bot’s Discord display name after saving.
2. Select **Choose picture** to preview a local PNG or JPEG up to 8 MiB and 4096 pixels per side. Studio crops the center to a square. **Undo picture** clears a pending change. **Reset picture** restores the global Discord avatar on save.
3. Turn on **Use Discord name in conversations** to follow the bot’s current name on this server. Chat and Cascade apply it on the next reply. Rejoin a Duplex call to pick up a new name. With the switch off, the existing character settings apply.
4. Choose **Save** for this server or **Cancel** to drop the draft. Only saving sends the cropped image to Discord. If a change fails, check [the bot’s permissions](DISCORD.md#server-profile) and use **Refresh** before trying again.

[![Server profile for a demo server with the bot nickname Luna and Discord name inheritance enabled](../../docs/media/kiku-server-profile.png)](../../docs/media/kiku-server-profile.png)

The preview uses synthetic data. Automated tests cover edits, resets, cancellation and server changes with simulated responses. No live Discord account or server was changed.

## Voice moderation

For optional recognition beyond phrase matches, see [Autonomy → Context moderation](AUTONOMY.md#context-moderation). Try **Preview only** before allowing a context match to affect a member. The steps below describe the underlying rules.

To time Kiku’s own mutes, deafens or moves, use [Companion → Autonomy → Moderation recovery](AUTONOMY.md#moderation-recovery). Review the pending count before disabling any timers. Automatic returns do not restart a call or reattach a microphone.

1. Start the bot. In the **Discord** group of the Studio sidebar, open **Moderation** directly below **Call** and select a server. Both rules start off. Enable **Funny** on its own for jokes, **Serious** on its own for moderation, or both. Switching a rule off keeps its settings. Upgrades preserve existing actions, points and disabled rules.
2. Enter phrases separated by commas or line breaks. Use up to 12 phrases for Funny and 50 for Serious, each with 2–64 characters including at least two letters or digits. Pick an action. Each **Move to channel** needs a destination on the same server.
3. Keep **Preview only** on and click **Save rules**. Test phrases in a transcribed call. **Refresh** shows the last result. Preview starts with zero test points on every save. The permission report remains available. Preview skips live actions and cooldowns. The moderation log omits speaker IDs and spoken words.
4. Check permissions and tell participants which rules apply. Turn off **Preview only** and save. Active kicks and bans need explicit confirmation on each live save. Changes apply to new transcript results, including during calls. Switching servers keeps unsaved edits separate. To pause live actions, enable preview and save again.

[![The shield marks Moderation in the Discord group and beside the page title. Demo rules show a warning and timeout, active points and friendships.](../../docs/media/kiku-moderation.png)](../../docs/media/kiku-moderation.png)

**Funny** requires a whole speech segment, for example “Kiku, Abflug!” matches “Kiku Abflug”. **Serious** accepts a sequence of whole words inside a segment. “Hey, you idiot!” matches “you idiot”, while “you idiots” does not. Serious wins if both match. Matching ignores case, spacing and punctuation. It cannot infer intent, distinguish quotations or join words split across segments. Start with specific phrases.

Only the current speaker's finalized transcript can trigger a voice moderation action. Kiku checks the attached microphone and the listening policy in **Settings → Connection**. Cascade already transcribes speech. For speech-to-speech, enable transcription in **Settings → Voice** and reconnect. Automatic memory is independent. The bot reports configured rules during Discord `/join` and `/callstatus` when transcription is enabled. Desktop joins can post a notice with **Safety → Announce Studio joins**.

**Moderation → Rules** contains Funny and Serious. **Moderation → Safety** can restrict them to individual channels, hold live Serious matches for review and record optional history with speaker IDs. Its separate signal preview covers loud audio, repetition and interruptions. [How Safety and Rules interact](DISCORD.md#voice-safety)

### Serious points

Select **Points** under **Serious action**. The first point triggers a warning in the text chat of the current voice channel. A second point triggers a five-minute timeout. These are editable defaults. Select a fixed action instead to respond directly without collecting points.

- Use **Add step** for up to eight steps. Each has an independent switch, a unique threshold of 1–1000 points and its own action. Saving sorts the steps. Keep at least one enabled when using points.
- Each non-overlapping match adds one point. If “du Idiot” and “Idiot” are both listed, “du Idiot” counts once. “Du Idiot, Idiot!” counts twice. Only the highest newly crossed step runs per segment. Between steps Kiku only records points.
- **Warn in voice chat** adds the speaker mention automatically. The 1–300 character text can include `{points}` for the total, or the number of matches in this segment for a fixed warning. Other mentions cannot ping anyone. Set each timeout to 1–40320 minutes.
- By default, totals expire 1440 minutes after the last recorded hit. Set 0 to disable expiry or choose up to 525600 minutes. **Reset after the highest enabled step** starts a fresh total after the last step succeeds. Turn it off to repeat the highest step on later hits, subject to cooldown.
- **Active points** shows up to 100 recent live totals on the selected server. **Reset points** asks for confirmation and clears just that member's live points, even while previewing. Existing Discord restrictions stay in place. Points survive restarts and are separate from friendship and personal backups.
- Cooldown defaults to 60 seconds per speaker and server. Pick **Off** or 10, 30, 60, 120 or 300 seconds. Fixed actions share the cooldown. In points mode the same step waits before repeating, but points still accumulate and a higher step can run immediately. A protected speaker, a stale call or a failed Discord action earns no points.

### Actions and permissions

Selecting a server under **Moderation → Rules** opens its permission report. Choose **Check permissions** to reopen it. The status beside the button covers enabled rules, including individual point steps. The dialog lists those first, then other actions, role hierarchy and move destinations. A missing right for an unused action does not affect the rule status.

![Discord permission report for a demo server showing a missing destination permission, available warning and timeout steps, and a missing server mute permission](../../docs/media/kiku-moderation-permissions.png)

| Status | Meaning |
| --- | --- |
| Available | The bot has the checked rights. The current speaker and role order are checked again at execution. |
| Limited | Access varies across channels, the destination is full or the current channel is also the destination. Check the explanation for that row. |
| Missing | The bot lacks a required permission. Check its role and channel overrides in Discord. |
| Unknown | Studio could not verify access. Check the bot connection and use **Refresh**. |

When Kiku is in voice, the current channel is the source. Otherwise the report considers the server's regular voice channels. A move requires a different destination, with space and access for both Kiku and the speaker. After changing permissions in Discord, use **Refresh** in the dialog to check the bot's membership again. **Esc** returns to the rules.

Choosing a restricted action or destination opens its report. You can continue editing and save a preview. When saving live rules with outstanding warnings, **Save anyway** accepts the warning. It grants no permissions and preserves the separate confirmation for kicks and bans.

The Windows screenshots use synthetic data. Tests exercised simulated Discord roles, channel overrides, server changes, keyboard controls and the local bridge. No live server permissions or members were changed.

Both rules support the four voice actions. Warning, timeout, kick and ban are exclusive to Serious. Only enable the permissions needed for the actions you choose.

| Action | Additional bot permission | Effect |
| --- | --- | --- |
| Move to channel | Move Members in both channels | Moves the speaker to a different regular voice channel with space. Both the bot and speaker need View Channel and Connect there. |
| Disconnect | Move Members | Removes the speaker from voice. They can rejoin. |
| Server mute | Mute Members | Prevents speaking until cleared in Discord. |
| Server deafen | Deafen Members | Prevents hearing until cleared in Discord. |
| Warn in voice chat | Send Messages in the voice channel | Pings the speaker with the configured text. Kiku omits the transcript. |
| Timeout | Moderate Members | Applies a timed server restriction. A longer active timeout stays in place. |
| Kick from server | Kick Members | Removes the speaker from the server. They can come back with an invite. |
| Ban from server | Ban Members | Bans the speaker until unbanned in Discord. Kiku preserves message history. |

Kiku skips bots, the server owner, configured operators, administrators, members with moderation or management permissions and members whose highest role equals or outranks Kiku's. Moving, disconnecting or server-muting the person who started the call ends Kiku's session. Eligible guests reconnect automatically in everyone mode once back and unmuted, unless they used `/leave`.

### Friendship and banter

**Who can trigger Funny** controls just the Funny action on this server. Choose **Anyone**, **Acquaintances (10+)**, **Friends (30+)** or **Close friends (60+)**. The default is **Friends**, including rules saved before v0.8.1. Preview reports when the speaker is below the minimum or has disabled banter. **Refresh** updates the private list of up to 50 recent speakers, including time, sessions, level and banter status. Keep this page private when sharing your screen.

Each Discord account has **one friendship across all servers on this Kiku installation**. The private list uses only speakers and nicknames from the selected server. Their scores and call totals include every server. A friend with 35 points on one server arrives with 35 points on another, where the minimum for Funny may be different. Separate installations keep independent databases.

When a microphone disconnects, Kiku credits audible activity and pauses of up to one minute between audible packets. Silence alone earns nothing. Background noise can count as activity. Each active minute adds 0.35 points, capped at 6 per session and 100 total, rounded to one decimal. After three days away from all servers, the score falls by 1.2 points per day. Scoring uses time counters and works even when transcription and automatic memory are off.

On upgrade Kiku combines earlier scores in order of last activity, applying idle decay between dates and capping the result at 100. It adds the call totals and keeps banter off if it was off on any server. This runs automatically in a SQLite transaction. Existing server rules, character profiles, nicknames and private memories stay separate.

Open **`/personality bond`** on the configured Discord command server to check your account. **Disable banter** blocks Funny actions across servers immediately, even for **Anyone**, and asks the dialogue model to avoid teasing. **Reset bond** clears your score and time across servers after confirmation, including elapsed activity in the current call. It leaves memories and the banter preference intact. Restoring a personal backup preserves the account's score and preference.

In Cascade, Kiku adjusts its tone for the current speaker and may tease gently from 30 points if the speaker plays along. Group instructions omit the speaker's private friendship history. Active Serious matches prompt a calm boundary, even for close friends. Model wording can vary. Discord actions always follow the configured rules and permissions. See [model support](../../VOICE-MODELS.md) for Duplex.

## Buttons and dropdowns

Buttons have a brushed surface with a narrow edge highlight. The reflection follows the pointer and the button dips when pressed. The compact controls in Brain share their toolbar texture and add reflections near the pointer. The tint carries through to tabs, switches and menus.

Open **Settings → Runtime** or **Test Center → Voice speed test** to try the dropdowns. The arrow turns as the list opens. A check mark stays beside the current choice as the highlight moves between rows. Long menus scroll and can open above the field when space is tight.

| Key | Action |
| --- | --- |
| Enter or Space | Open the focused menu or select the highlighted option |
| Up or Down | Open the menu or move one row |
| Home or End | Move to the first or last item in the open list |
| Esc | Cancel and return focus to the field |
| Tab | Close the menu and continue to the next control |

Clicking outside dismisses the menu without changing the selection. Disable **Idle animations** in Appearance to stop the moving reflections.

[![Lavender GPU offload menu with Full selected and 22 layers highlighted](../../docs/media/kiku-dropdown.png)](../../docs/media/kiku-dropdown.png)

## Finding your way around

The icon in a page title matches the one in the sidebar. A vertical mark identifies the open page. Underlined tabs identify the current section in **Settings** and **Test Center** and stay visible while the content scrolls. A right arrow on a shortcut opens another view.

| Sidebar group | Pages |
| --- | --- |
| Workspace | Overview, Call, Models, Voices |
| Discord | [Moderation](#voice-moderation), [Chat](DISCORD.md#chat-and-recaps), [AI Actions](DISCORD-ACTIONS.md), [Gaming](DISCORD-SOCIAL.md#gaming), [Events](DISCORD-SOCIAL.md#events), [Soundboard](DISCORD-SOUNDBOARD.md) |
| Companion | Brain, Personality, [Autonomy](AUTONOMY.md), [Relationships](DISCORD-SOCIAL.md#relationships), Kiku Waifu |
| Tools | Test Center |
| App | Settings, Logs |

Scroll the sidebar for more pages. Settings, Logs and Loaded models stay pinned. Below 670 px the sidebar becomes an icon rail. Hover over an icon to see its label. The pinned **Loaded models** shortcut opens the worker list in Test Center. The status strip keeps the stack estimate and Unload action visible and adds the model, call status and Refresh when space allows. Downloads remain visible across pages. During a call, unloading a required Cascade worker pauses replies. **Resume models** restores the selected stages and **Models** lets you choose replacements. [Connected call preview](../../docs/STUDIO.md#change-models-during-a-call)

Press **Enter** or **Space** on a focused sidebar item to open it. Use the arrows beside the logo or press **Alt + Left** and **Alt + Right** to revisit a page or section. History stores up to 32 destinations for this session. Returning to a view does not repeat actions such as joining a call or starting a test. Returning to **Moderation** refreshes server data, preserves drafts for available servers and closes pending confirmations. **Settings** remembers its own last section.

### Calls

**Overview** and **Call** share a banner with the same primary action. **Set target user** opens **Settings → Connection** and focuses the Discord user ID field. A valid ID saves automatically after a short pause. **Join user** connects to the configured user's current voice channel. Once connected, **Leave call** replaces it. Use **Browse channels** to open Call and choose a specific server channel. Click **Refresh** beside **Voice channels** to update the list.

### Voice and models

**Models → By task** shows the current choice for each job. Select a row to inspect alternatives. Opening a task leaves your call and model selections unchanged. Use **By task** or **Alt + Left** to return. **Library** keeps the full catalog, including speech-to-speech models. **Loaded models** shows running workers.

![Studio’s By task view with separate recognition, reply, voice and memory models. Discord tools use the conversation model. Synthetic setup.](../../docs/media/kiku-model-tasks.png)

| Task | What to choose |
| --- | --- |
| Speech recognition | Pick a recognizer for the language and number of speakers. Check the runtime instructions on the card. |
| Conversation | Choose a local model or open **API models**. Either can use relevant memories. **Use local replies** restores the local selection. |
| Voice | Open **Choose local voice**, a speech API or **Lab voices** where available. Speech providers read replies aloud. |
| Brain builder | Use Conversation or choose a separate model to extract memories. Optional embeddings help search. |
| Discord tools | Choose an independent model, share Conversation or turn planning off. The row shows which model is consulted. It must return valid structured output. Check **AI Actions**, **Events** and **Autonomy** for server permissions and participant consent. |

Open **Brain builder** or **Discord tools** and click **Choose model**. Search the provider catalog or choose **Installed**. Under **Apply model to**, enable one or more tasks. The button names the task or the number of tasks that will change. **Keep** leaves that task on its previous model. **Cancel** returns without changing any assignment. Change assignments between calls.

**Use Conversation** replaces the task's independent choice. Under **Conversation**, the switches in **Also use this model for** show which tasks share that model. A separate assignment is named beside its switch. **Turn off** in Discord tools stops model planning while keeping explicit commands and normal chat available. **Local builder** resumes the regular Brain model without erasing memories.

![Conversation switches with a synthetic local model and Discord tools enabled](../../docs/media/kiku-conversation-tasks.png)

An **!** beside **Models** signals a missing assignment or setup issue. Click the warning to open **Discord tools** or **Brain builder**. The notice clears when the relevant model is configured. A separate builder can be selected without being loaded yet. Embeddings alone cannot create memories. When **Discord tools** is off, the notice explains that planning is off. Calls and manual commands stay available.

![Two actionable notices for an unassigned Brain builder and disabled Discord tool planning in a synthetic workspace](../../docs/media/kiku-model-warnings.png)

A new hosted model needs its own opt-in for each task. Check the provider shown before switching on. Tool requests may include messages and call context. Brain sends authorized transcript batches, including queued lines and recent transcript context. The text itself can contain names. Provider charges may apply. Check [model sharing requirements](MODELS.md#conversation-tasks) if the option is unavailable.

**Selected** indicates a saved choice. **Loaded** indicates a running model. When a Lab voice declares a compatible role, open it from Conversation or Brain builder to inspect it. Studio shows **Shared with Voice** only after the running worker passes the role check. A missing runtime or a preferred sharing setting alone cannot confirm sharing. [See the narrow layout with a simulated shared voice](../../docs/media/kiku-model-shared.png).

In **Overview**, the **Semi-full-duplex** switch sits above the pipeline. Turn it off to use the three-stage cascade. The microphone represents speech recognition, the speech bubble represents conversation and the speaker represents voice output. **Models** uses those same symbols in its library. **Test Center → Voice speed test** uses them on its selectors. **Voices** manages reference recordings and voice descriptions. For VoxCPM2, switch between **Voice Design** and **Reference audio**. The active label shows the choice used for synthesis. Select or save a preset to activate it. Use **Choose test audio** to select a separate recording for the speed test. Both file pickers detect the format and convert audio locally.

For [local S2-Pro](../../docs/STUDIO.md#local-s2-pro) or [local Drama 3](../../docs/STUDIO.md#local-drama-3), open **Voices → Choose local voice**. Studio shows the model download separately from the Fish Speech runtime. **Use** becomes available when both are present. Check the required free VRAM and RAM before loading. S2-Pro moves weights from RAM to the GPU. Drama 3 also reads weights from SSD as it speaks. The estimated read volume counts requests to the file system, including those served from cache. **Models** offers a speed test after selection. The hosted option stays under **Fish Audio API**.

![S2-Pro as a local voice with estimated resource use, shown with sample data](../../docs/media/kiku-s2-pro.png)

![Local Drama 3 entry with the CUDA requirement and its own Use button, shown with sample data](../../docs/media/kiku-drama-3.png)

For local Drama 3, **SSD offloading** offers a [second drive](../../docs/STUDIO.md#optional-ssd-cache) if Windows confirms a separate SSD with room for a cache. **Not now** skips creation. **Create cache on** requests about 20 GiB on the named SSD. After verification, switch between **Model drive** and **Split reads** outside calls. **Conversation** and **Brain building** show their separate model selections. The [shared Fish text path](../../docs/STUDIO.md#fish-text-compatibility) is unavailable for both current voices.

![Optional cache and separate text preferences in Voices with sample data](../../docs/media/kiku-fish-settings.png)

The version under **Kiku Studio** in the top bar and beside **Settings** comes from the same package version as **Settings → Runtime**. In compact windows it appears under the logo.

Open **Settings → API keys** to save, replace or remove Fish Audio, ElevenLabs and OpenRouter keys. Studio masks new input and clears unsaved keys when you leave. The fields never display stored values. The bundled host reads changes from the private local `.env` file.

In **Voices**, use **Choose local voice**, **Fish Audio API**, **ElevenLabs API** or **OpenRouter API**. OpenRouter supports public browsing without a key. Opening the provider refreshes the catalog. **Fetch models** repeats the refresh. **Free only** filters to zero-priced speech routes. Batch-only models are labeled and unavailable for calls. Search by model or provider and use **Lowest cost** or **Highest cost** for estimated USD per minute. **Name** restores alphabetical order. Fish Audio and ElevenLabs load on first use with a saved key and refresh with **Fetch**. Outside calls, use **Preview** and **Stop** to hear an existing sample on your default output device without activating the voice. Search and click a voice to fill the ID. Editing leaves the current voice active until **Use API voice**. A dismissible popup reports fetch and speech errors, including during calls. The notice in **Test Center** identifies the provider receiving the generated reply. [Speech API setup](../../docs/STUDIO.md#speech-apis)

In **Models → Compare setups**, select a profile and use **Filters** to keep one stage, require voice features or limit results to installed models. The same microphone, speech bubble and speaker identify each stage. **Use next call** saves all three choices. Duplex offers **Load model** instead. [Read the selection guide](MODELS.md#compare-setups).

The **Brain** summary shows people, memories and items in review, along with selected memory components when reported. Use **Open Brain** to explore the graph. The **GPU memory** card links to **Loaded models**. Use **Models** on the worker list to return to the library.

## Brain

### Review a learned expression

In **Brain**, open Kiku’s **Vocabulary → Slang** branch or a speaker's **Communication → Inside jokes** branch. Click a pending point and **Review suggestion** to open its inspector. Read the source before clicking **Approve memory**. Approval allows future recall for authorized listeners. [Example and limits](../../docs/STUDIO.md#slang-and-inside-jokes).

### Live captions

**Next queued** marks a follow-up held behind a slow Discord API response. **Brain queued** and **Brain checking…** refer to permitted transcripts. **No new facts** means the batch produced no new evidence. **No eligible facts** indicates filtering. **Check delayed** or **Check blocked** indicates a processing problem. A confirmed match to a live caption can show **Awaiting review** or **Evidence linked**. In narrow windows hover over the short label for details.

After hanging up, the worker can finish queued checks without listening. Studio temporarily blocks model changes during shared or API extraction. Once that check ends, reapply the desired selection.

Open **Brain** during a Discord or local microphone call. Captions fade in under the speaker’s name in the graph. They stay visible while the recognizer updates the text and for three seconds after the final result. For Kiku, the three seconds start after the last audio reaches playback. Reduced motion skips the fades.

The status beside the colored dot at the bottom stays visible with **CC** off. It follows the conversation model, including the provider and model ID for a Studio API selection. Custom servers show **Configured endpoint**. Hover over a shortened name to see it in full.

- **Mic active** indicates input level alone. **Speech detected** and **Transcribing** depend on recognizer events. A final-only recognizer can skip these steps.
- **Preparing reply** covers context assembly. **Waiting for response** lasts until the first response data. **Generating reply** can overlap voice playback and includes streamed data held for validation. A non-streaming response can go straight to **Preparing voice**. **Speaking** follows playback. Wider views show elapsed time since the reply started.
- **Reply interrupted** and brief errors such as **Rate limit reached**, **Response timed out** or **Voice output failed** stay visible for eight seconds, even if a new turn starts. A stopped recognizer can show **Recognition failed** while that stream remains in the call. The bar clears when the call ends.
- Direct replies skip the model stage. Speech-to-speech mode shows input and playback activity where available. It has no separate text generation stream.

Select the up arrow beside **CC** to open transcript history below the graph. Use **Earlier captions** to read recent turns and **Latest captions** to return to the newest. Scroll inside a long history entry to read the full text. **CC** hides or shows captions without changing the call.

- A waveform next to the name marks speech in progress. Live text can change until the recognizer finishes. Final-only recognizers provide the completed line. An audio-only backend without recognition cannot provide user captions.
- **Voice** shows a Cascade sentence or clause when its first audio reaches the output queue's playback marker. An interruption can cut off the rest of the displayed sentence. Direct speech-to-speech audio without a text track has no assistant captions.
- **Brain available** means a recent read check succeeded for the latest speaker and the current audience. **Recall restricted** indicates that the full group cannot use this scope. **Brain unavailable** means the service check failed. A successful read says nothing about whether a particular fact was found or the extraction model is running.
- A thread appears only for a matching transcript ID, speaker and active memory permission. It accelerates gently along the visible branch and slows near its destination. The full trip takes 2.1 seconds, with longer segments getting more time. A new point, its label and its connection appear together when the thread reaches the destination. Existing points stay visible when a speaker adds evidence. For a profile outside the inspected scope, it ends at the speaker and shows a category. **In review** means the proposal is awaiting approval. With reduced motion the link appears without traveling.
- Tell participants before enabling recognition. The local view holds up to 40 recent turns for about two minutes per call. Leaving the call clears the view. Brain evidence storage and optional channel debugging have their own settings. Hiding captions does not disable either.

[Watch the synthetic Studio demo](https://github.com/levox00/Kiku/releases/download/v0.50.2/Kiku-Brain-Flow.mp4). The timeline and memories in this silent recording are staged. To reproduce it with a debug build, run the following command from the project root.

```powershell
.\control\target\debug\kiku-studio.exe --scene brain-live --size 1440x1010 --scale 1 --video brain-live.mp4 --fps 30 --duration 18
```

### Graph navigation

The graph uses the authorized snapshot and event stream. **Branches** is the default layout. Each person has a separate sector around the AI. Folders, subfolders and memories fan out from their owner. Crowded branches spread across several rings. Shared or unrelated points keep their regular graph connections. You can still choose **Organic** and the other layouts in **Graph controls → Layout**.

The overview places names before other labels and leaves labels out when they would cover a point or another name. Hover over a portrait to see its name. Zoom in or select a person or the AI to see more detail. Select a folder to follow its branches or a memory to read it, then use the breadcrumb or **Full brain** to return. Pins stay in place, so manually pinned points can still overlap.

[![Six demo profiles, each with a separate fan of memories around Kiku](../../docs/media/kiku-brain.png)](../../docs/media/kiku-brain.png)

The [folder overview](../../docs/media/kiku-brain-folders.png) and [project detail](../../docs/media/kiku-brain-folder-detail.png) show the same synthetic profile. These are isolated Studio captures. Layout tests also check outward links and point spacing in graphs with up to 496 nodes at two canvas sizes, 340 × 210 and 1000 × 730.

Hover over a person in the graph or the inspector to highlight the matching portrait and connections. With labels and links enabled, the overview shows up to eight nearby memory labels where space permits. Move away to hide them.

Hover over a visible line to see its two ends. Click the line to pin the preview in the lower left. Choose a person to explore their memories or select a memory to read it in place. Press **Esc**, click **×** or click empty space to dismiss the preview. If the inspector covers the graph on a small screen, close it to explore lines.

Drag the background or a line to pan, drag a node to move it, and scroll to zoom around the pointer. Drag the percentage in the lower right horizontally to zoom around the center. Double-click it to set the zoom to 100%. The adjacent controls frame the graph and center the AI. Right-click a node to inspect, focus or pin it. The toolbar opens filters, graph controls and the inspector. On smaller windows the inspector overlays the canvas. The **Activity** drawer shows recent events. Pausing the visualization leaves data ingestion running.

The default desktop activity bar displays **pending** or **stalled** while the current profile has unprocessed transcripts. See [Memory folders](../../docs/STUDIO.md#memory-folders).

### People and pictures

Open **Inspector** from the full graph to browse up to 40 people by name. Select a row to zoom to the person's memories. The bot requests each member's server avatar, falling back to their global picture or Discord's default image. Kiku uses IDs to keep people with identical display names separate. Initials appear while loading or when a picture is unavailable. The desktop keeps up to 128 profiles in memory and prioritizes the selected person. New visible profiles can load Discord pictures even before they have a memory. With pictures enabled and Brain visible, Kiku checks again after about ten minutes. Temporary failures keep the last picture and retry after 90 seconds. Local replacements take priority.

Right-click a Discord person in the graph and select **Change picture…**. In the inspector, right-click a person in the list or their header picture to open the picker directly. **Overview → Choose picture** remains available.

[![The Change picture action beside a fictional person's portrait in the Brain graph](../../docs/media/kiku-picture-menu.png)](../../docs/media/kiku-picture-menu.png)

*Windows debug build connected to an isolated local test bridge. The Live badge indicates the bridge connection. All people and memories in this preview are synthetic.*

| Input | Limits | Result |
| --- | --- | --- |
| PNG, JPEG (including JFIF), WebP, GIF, BMP, ICO, TIFF | 8 MiB and 4096 pixels per side | Static image, first frame for animations |
| MP4, MOV, WebM, MKV | 64 MiB, up to 16,777,216 pixels per frame, eight-second import timeout | First video frame, using an FFmpeg-supported codec. Requires `ffmpeg` on PATH. |

Kiku crops the center to a square and saves a 128 × 128 PNG in `%LOCALAPPDATA%\Kiku\portraits\<user-id>.png`. This replaces the picture locally for that Discord account across servers. A successful import turns on picture display. Canceling or choosing an unreadable file keeps the previous picture. **Use Discord** deletes only the local copy. The original file stays in place. Kiku never uploads your replacement. **Graph controls → Display → Profile pictures and AI mark** hides the pictures and stops new requests.

### Motion

Reflections follow curved links and rotate around portraits. Hovered connections take priority over idle links. These highlights are decorative. **Graph controls → Animation** includes **Connection glints**, speed, intensity and reduced motion. Pause, reduced motion and disabling **Settings → Appearance → Idle animations** stop the idle effects.

## Frame timing

The Windows launcher uses Cargo's dev build. Kiku sets `opt-level = 1` for Rune in that profile to speed up layout and drawing. The first build after the update recompiles Rune.

In a local Windows capture of v0.5.1 at 1320×840, a 20.5-second script opened both runtime menus, changed the tint and navigated to the Brain controls. The median CPU time per frame went from 14.8 ms to 8.0 ms with the optimization. Of 1,229 frames after startup, 304 took longer than 16.7 ms before the change and 10 did in the final capture. This measures a scripted render on one machine. It does not measure live call performance.

## Preview checks

In an isolated Windows run, the sidebar opened Moderation from Settings, saved preview rules for a simulated server and refreshed them. Back navigation fetched the rules again without another save. Rust tests covered keyboard access, narrow layouts, returning to the last Settings section, keeping drafts and dismissing pending confirmations.

The `moderation` scene uses synthetic rules, channels and speakers. Rust tests exercised the editor, confirmations and control access at widths of 420, 710 and 1100 pixels. Tests with local SQLite and simulated Discord requests covered warnings, escalation, duplicate recognition events, protections, resets and separate servers. Dialogue tests inspected prompts with simulated model responses. No live Discord moderation was performed.

The **By task** screenshots use the isolated `model-tasks`, `model-dialog`, `model-missing` and `model-shared` scenes. The local and shared routes, GPU values and model states are synthetic. Tests exercise keyboard selection, back navigation, API voice inspection and separate Brain and tool routing.

The Overview, Call and Test Center screenshots use the isolated `workspace-preview` scene with simulated channels, GPU readings and model states. The Runtime screenshots use `appearance`. No live call, voice test or model switch was performed for these captures. Menu tests include keyboard navigation, selecting the last of 24 demo models, cancellation, switching to CPU and fitting an open list in a 420×400 window.

The screenshots come from the Windows debug build with synthetic data and six fictional illustrated portraits. The inspector preview uses the fourth swatch, lavender. The picture menu was captured separately using the isolated bridge to exercise the Discord person actions.

Scripted input in the native window renderer exercised banner pulls, color previews, inspector highlighting, line selection, opening a person or memory, panning, zoom dragging and double-click reset. Rust tests also cover filtered links, canceling a preview, keeping the zoom center fixed and dragging out and back across the same link. At the same timestamp, two pointer positions over the Appearance banner produced identical frames with idle animations disabled and different frames with them enabled. Rust tests check settling at 30, 60 and 120 updates per second, pointer exit and navigation under reduced motion.

The portrait tests used the installed Discord library with synthetic members and simulated downloads. An isolated bridge and desktop run showed a picture and an initial for two members with the same name. Rust tests exercised the image decoders, thumbnail creation, invalid input and local reset. Scripted desktop runs used synthetic video files and simulated picker responses to check the four video containers, cancellation and reset. No live Discord account or private memories were used.

Run these commands from the project root to capture the default tint.

```powershell
cargo build --locked --manifest-path control/Cargo.toml
$env:HARU_WINDOW = "1320x840"
.\control\target\debug\kiku-studio.exe --scene brain-rich --scale 1 --snap control/target/brain.png
$env:HARU_WINDOW = "1180x900"
.\control\target\debug\kiku-studio.exe --scene brain-folders --scale 1 --snap control/target/folders.png
.\control\target\debug\kiku-studio.exe --scene brain-folder-detail --scale 1 --snap control/target/folder-detail.png
$env:HARU_WINDOW = "1380x1500"
.\control\target\debug\kiku-studio.exe --scene moderation --scale 1 --snap control/target/moderation.png
$env:HARU_WINDOW = "1280x800"
.\control\target\debug\kiku-studio.exe --scene workspace-preview --scale 1 --snap control/target/overview.png
$env:HARU_WINDOW = "1280x720"
.\control\target\debug\kiku-studio.exe --scene appearance --scale 1 --snap control/target/appearance.png
$env:HARU_WINDOW = "1180x830"
.\control\target\debug\kiku-studio.exe --scene voice-api --scale 1 --snap control/target/voice-api.png
.\control\target\debug\kiku-studio.exe --scene api-keys --scale 1 --snap control/target/api-keys.png
$env:HARU_WINDOW = "1180x850"
$env:KIKU_INTEGRATION_PAGE = "profile"
.\control\target\debug\kiku-studio.exe --scene integrations --scale 1 --snap control/target/server-profile.png
$env:KIKU_INTEGRATION_PAGE = "character"
.\control\target\debug\kiku-studio.exe --scene integrations --scale 1 --snap control/target/character.png
Remove-Item Env:KIKU_INTEGRATION_PAGE
```

These preview scenes skip live initialization and preference writes. Earlier isolated checks covered Appearance, Connection, Voice, Runtime, the inspector and graph layout at seven sizes from 420×400 to 1400×900. The Appearance captures at two and four seconds matched with idle motion off and differed with it on. An offline restart in a separate local profile restored the tint and motion setting. No live Discord call or production memory session was used. The debug renderer exceeded the 16.7 ms frame budget during some transitions.
