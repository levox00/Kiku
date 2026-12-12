# Discord images and game frames

Open **Discord → Gaming** in Kiku Studio. **Image requests** and **Operator game frame** start off. These controls are per server.

## Set up the model

Run a local vision model that accepts OpenAI-style chat completions with an inline image. Kiku does not install or launch this model. Set both variables in the local `.env` and restart Kiku. Replace the example port and model name with the ones your server uses.

```dotenv
KIKU_VISION_URL=http://127.0.0.1:8089/v1/chat/completions
KIKU_VISION_MODEL=local-vision-model
```

Use the full HTTP or HTTPS endpoint ending in `/chat/completions`. The client accepts `127.0.0.1`, `[::1]` and `localhost` (sent to `127.0.0.1`). Credentials, URL parameters, fragments and redirects are rejected. Use a server that processes requests locally. Check its logging and forwarding settings before sending private images.

## Ask about a screenshot or meme

1. Choose the Discord server. Turn on **Gaming commands** and **Image requests**.
2. Select one **Allowed channel**, set the reply style and cooldown, then choose **Save**. Members who can write there can request an image description. Kiku needs permission to view the channel and send messages.
3. In that channel, attach **one JPEG, PNG or WebP up to 4 MiB** to the same message as a direct mention, for example `@Kiku schau mal`, `@Kiku look at this`, `@Kiku Spielbild` or `@Kiku meme`.

Kiku fetches only the attachment from Discord's CDN for that message. Links, embeds and replies to earlier uploads do not provide an image. The model receives the image bytes, response instructions and language setting. Its answer appears in the channel, so crop out private information before uploading. Image descriptions can be wrong.

## Ask about a local game frame

This optional voice command is for configured Discord operators. It requires a working Cascade call, transcription and speech output.

1. Choose the **voice channel** as the allowed channel and enable **Operator game frame**. Save the settings.
2. Configure a separate game capture tool to export a JPEG on demand. On the machine running Kiku, put it at

   ```text
   <dataDir>/game-shares/<server ID>/<operator user ID>/frame.jpg
   ```

   The default data directory is `data/companion-studio`. Use the numeric Discord server ID and your own numeric account ID. The file must be a regular JPEG up to 4 MiB, at most 15 seconds old. Use ordinary directories without links. Limit capture to the game and protect this directory from other writers.
3. With your microphone connected to Kiku in that same call, export a fresh frame and say **“Kiku Spielbild”** or **“Kiku game frame”**. Everyone in the call can hear the answer. If the audience or microphone changes before playback, request another fresh frame.

Kiku never opens a desktop capture or a Discord screen share. Chat uploads cannot select a local file. A local frame stays on disk until you or the capture tool remove it. Disable the switch, stop your exporter and delete the frame when finished.

## Check a request

Refresh **Gaming** to see a short result. Verify the selected server, channel, model endpoint and permissions. A cooldown applies per person on the server, including failed attempts. Only one image request runs at a time. The request has a 30-second budget. Kiku does not save copies of downloaded attachments, model responses or prompts from individual requests in the integration result.

Run `node --test test/integration-vision.test.js` for isolated tests with simulated Discord events, synthetic image bytes, a temporary frame file and mocked model and CDN responses. These tests use no live Discord connection, game capture or vision model.
