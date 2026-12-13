# Discord actions

In **Discord → AI Actions**, choose a server, enable **Discord actions**, select **Chat mentions** or **Voice requests**, and switch on the individual actions. All switches start off. **Request access** starts with Kiku operators. You can choose Manage Server, one server role, or everyone. Limit chat requests to one channel if needed. The default cooldown is 30 seconds per requester and action on this server.

[![AI Actions on a synthetic server with Manage Server selected and Join call enabled under Voice rooms and teams](../../docs/media/kiku-actions.png)](../../docs/media/kiku-actions.png)

Start a message with an actual mention of Kiku in a text or voice channel, or say “Kiku,” before a request in a call. Voice requests require final speech recognition. Review the confirmation in the same channel’s chat. The request expires after 90 seconds, including any additional steps. Only the requester can start the action. Settings, permissions, membership and the current call are checked again. Pending buttons expire on restart.

| Action | German | English |
| --- | --- | --- |
| Private voice room | Erstell uns einen privaten Gaming-Channel. | Create us a private gaming channel. |
| Two random teams | Mach zwei Teams. | Split us into two teams. |
| Group move | Verschieb uns alle in den zweiten Channel. | Move us to the second channel. |
| Poll with saved choices | Mach eine Abstimmung, was wir heute spielen. | Start a poll about tonight’s game. |
| Poll with choices | Umfrage Spiel? \| Minecraft \| Valorant | Poll Game? \| Minecraft \| Valorant |
| Personal reminder | Erinnere mich morgen um 18 Uhr ans Training. | Remind me in 20 minutes to train. |
| Cosmetic role | Gib Max die Minecraft-Rolle. | Give me the Minecraft role. |
| Temporary nickname | Ändere meinen Discord-Namen in Pixel. | Set my Discord nickname to Pixel. |
| Random nickname | Spitznamen-Roulette | Nickname roulette |

## Permissions and limits

Kiku needs View Channel and Send Messages for previews. Previews and rosters are visible in channel chat and suppress mention notifications.

- **Private rooms** require Manage Channels, Manage Roles, View Channel, Connect and Speak. Kiku grants access to the selected call participants and itself. Server administrators retain access. Say “mir” or “me” for a personal room. Rooms remain until someone removes them. Creating a room leaves everyone in place.
- **Group requests** use 2–24 participants sharing a microphone with Kiku in its current call. For moves, select the first or second configured channel by position, exact name or channel mention. Team moves require two different rooms. Each person must click **Opt in** in voice chat, including the requester if they want to move. The requester then chooses **Move volunteers**. Kiku needs Move Members and channel access at both ends. Members need access to their destination and a lower role than Kiku. Moving the original caller ends Kiku’s call.
- **Polls** require Send Polls for Kiku and the requester. Use 2–10 distinct answers separated by `|`, or configure defaults. **Extract spoken options** optionally sends an explicit poll question containing “or” or “oder” to the configured dialogue model. Only options copied from the question can replace the defaults. The requester reviews the result. Command selection always uses the original request.
- **Roles** require Manage Roles for Kiku and a single configured cosmetic role below Kiku. It must have no server permissions or channel grants. Keep it separate from roles that grant access to Kiku or other tools. Granting it to someone else requires Manage Roles for the requester and **Accept role** from the recipient. Use an actual user mention in chat if a single name cannot be resolved uniquely from the member cache.
- **Nicknames** apply only to the requester. The member needs Change Nickname, and Kiku needs Manage Nicknames and a higher role. Roulette shows the proposed name first. “Call me” and “Nenn mich” are separate social preferences.

## Join call

1. On the server configured for slash commands, turn on **Discord actions**, **Chat mentions** and **Voice rooms and teams → Join call**. Choose **Request access** and **Save**. The switch starts off, including on upgrade.
2. Enter a regular voice channel where Kiku has View Channel, Connect and Speak. In an allowed text or voice chat, select the actual bot mention at the start of the message. Kiku needs View Channel and Send Messages there.
3. Try `@Kiku join`, `@Kiku komm in den Call` or `@Kiku kannst du bitte dem Voice-Call beitreten?`. Only the requester can choose **Confirm** within 90 seconds. Kiku shows the microphone notice privately and starts the same call flow as `/join`. Use `/leave` to stop.

The request uses your current voice channel. It expires if you leave, switch channels or lose access. Kiku keeps an existing call in place. Use `/join` to participate in an existing group call if the active speech model supports it.

**Troubleshooting.** Check the activity line on **AI Actions** for disabled actions, channel limits, permissions or cooldowns. Chat replies and voice requests can stay off. With **Chat → AI replies** enabled, a bare mention offers a short hint. The chat model cannot initiate a call.

The integration test simulates Discord messages and button clicks and runs the call logic up to the voice connection boundary. It checks the privacy notice and cancellation when the requester’s channel, session, permissions or settings change.

## Scheduled work

Reminder times use the computer’s time zone. Use today, tomorrow, or a delay in minutes or hours up to 30 days. Each person can have five pending reminders per server. The confirmation shows the time and omits the body. The original chat request remains visible. Delivery is by DM only and requires continued access when due. Blocked DMs and revoked access cancel delivery.

Pending reminder text, temporary and previous nicknames, identifiers and due times are stored locally in SQLite. Protect the database and backups. Kiku checks scheduled work while running and resumes after restart. Reminders expire one day after the due time. Nickname restores continue even if the feature is disabled, leave later manual edits alone and retry temporary failures for up to seven days. Check permissions and restore manually if needed.

The isolated tests in `test/integration-actions.test.js` use discord.js, in-memory SQLite and simulated Discord requests. They do not contact a live server.
