# Optional Rust gateway for the Kiku Discord bot

Studio can connect to Discord through Twilight in a Rust process. This preview ports the Discord Gateway transport. The built-in JavaScript gateway stays enabled by default.

## Try it

1. Set up Kiku and the Discord bot as usual. Keep your existing local DISCORD_TOKEN, server ID and operator configuration. The authenticated READY event supplies the bot ID.
2. With a current stable Rust toolchain, run the following command at the repository root.

~~~sh
cargo build --locked --release --manifest-path bot/Cargo.toml
~~~

3. Set KIKU_RUST_BOT=1 in the local .env file or the environment used to launch Studio. Start the bundled Discord bot from Studio. Leave the local microphone mode and custom BOT_ENTRY settings as they are.
4. To switch back, remove the flag or set it to 0 and restart the bot after the call ends. Rebuild the binary after gateway updates.

If the binary is absent, Studio warns and uses the built-in gateway before logging in. An incompatible protocol, a rejected login or a terminal process failure ends the connection. Check the build, token and enabled Discord intents before reconnecting. Studio never launches a second gateway to take over an active session.

## What runs where

- [Rust](src/main.rs) owns each shard's WebSocket, authentication, heartbeat, rate limiting, reconnect and session resume. It accepts presence, voice, member and soundboard requests from Studio.
- [The adapter](../setup/discord-gateway.mjs) connects those shards to the existing discord.js client. It passes the token once over a private pipe after a protocol check. The child receives a filtered environment, has no control port and stops when the pipe closes. Never log the pipes. Events may contain message content, interaction tokens and ephemeral voice credentials.
- [Studio](../setup/studio-host.mjs) owns the authenticated control API, command registration, REST requests, permissions, moderation and integrations. It retains one set of model workers, settings and storage. [Live calls](../src/live.js) use the existing Discord voice connection, audio playback, listening rules and consent checks.
- Local microphone mode, custom bot entry points, the updater and API-key settings require no Rust gateway.

## Verify

~~~sh
cargo test --locked --manifest-path bot/Cargo.toml
node --test test/discord-gateway.test.js test/live.test.js test/setup.test.js test/studio-session.test.js
~~~

Offline tests use a loopback WebSocket and simulated Discord events. Before adopting this preview for live calls, verify the following in a private test guild with consenting participants.

1. Connect once. Check bot identity, existing slash commands and Studio connection status.
2. Join from Studio and confirm two-way audio. Change the listening list during the call. Check server mute, unmute and guest opt-out.
3. Check moderation permissions and confirm unrelated guild commands are still present.
4. Leave and stop the bot. Confirm the channel, gateway process and audio subscriptions are released.
