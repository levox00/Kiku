# Kiku Discord gateway

Kiku Studio uses the Rust gateway for every bundled Discord session. The Windows installer includes it. Your existing local DISCORD_TOKEN, guild and operator configuration still work. Discord's READY event supplies the bot ID. Local microphone mode does not start the gateway.

For a developer checkout, build with a current stable Rust toolchain from the repository root.

~~~sh
cargo build --locked --release --manifest-path bot/Cargo.toml
~~~

If the binary is missing, Discord startup stops. Reinstall Studio or rebuild the gateway. The previous optional JavaScript gateway is archived on [legacy/javascript-bot](https://github.com/levox00/Kiku/tree/legacy/javascript-bot).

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

Offline tests use a loopback WebSocket and simulated Discord events. For a live check, verify the following in a private test guild with consenting participants.

1. Connect once. Check bot identity, existing slash commands and Studio connection status.
2. Join from Studio and confirm two-way audio. Change the listening list during the call. Check server mute, unmute and guest opt-out.
3. Check moderation permissions and confirm unrelated guild commands are still present.
4. Leave and stop the bot. Confirm the channel, gateway process and audio subscriptions are released.
