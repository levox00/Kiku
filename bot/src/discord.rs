//! Serenity event handler for the Rust runtime.

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::{json, Value};

use serenity::all::{
    ChannelId, CommandDataOptionValue, Context, CreateCommand, CreateInteractionResponse,
    CreateInteractionResponseMessage, EventHandler, GatewayIntents, GuildId, Interaction, Ready,
    VoiceState,
};
use songbird::SerenityInit;

use crate::live::LiveCalls;
use crate::runtime::Runtime;

pub struct Bot {
    pub runtime: Arc<Runtime>,
    pub guild_id: GuildId,
}

/// Cached Discord facts for the Rune control API.
pub struct SerenityDiscord {
    pub cache: Arc<serenity::cache::Cache>,
    pub http: Arc<serenity::http::Http>,
    pub guild_id: GuildId,
    pub operators: HashSet<String>,
    pub live: Arc<crate::live::LiveCalls>,
    pub songbird: Arc<songbird::Songbird>,
}

impl SerenityDiscord {
    pub fn new(
        cache: Arc<serenity::cache::Cache>,
        http: Arc<serenity::http::Http>,
        guild_id: GuildId,
        operators: HashSet<String>,
        live: Arc<crate::live::LiveCalls>,
        songbird: Arc<songbird::Songbird>,
    ) -> Self {
        Self { cache, http, guild_id, operators, live, songbird }
    }
}

#[serenity::async_trait]
impl crate::api::DiscordSource for SerenityDiscord {
    fn servers(&self) -> Vec<Value> {
        let mut out = Vec::new();
        for id in self.cache.guilds() {
            let Some(guild) = self.cache.guild(id) else {
                continue;
            };
            let mut voice = Vec::new();
            for channel in guild.channels.values() {
                if channel.kind != serenity::all::ChannelType::Voice && channel.kind != serenity::all::ChannelType::Stage {
                    continue;
                }
                let members: Vec<Value> = guild
                    .voice_states
                    .iter()
                    .filter(|(_, state)| state.channel_id == Some(channel.id))
                    .map(|(user, _)| {
                        let name = guild
                            .members
                            .get(user)
                            .map(|member| member.display_name().to_string())
                            .unwrap_or_else(|| user.to_string());
                        json!({"id": user.to_string(), "name": name})
                    })
                    .collect();
                voice.push(json!({
                    "id": channel.id.to_string(),
                    "name": channel.name,
                    "members": members
                }));
            }
            out.push(json!({
                "id": guild.id.to_string(),
                "name": guild.name,
                "icon": guild.icon_url(),
                "members": guild.member_count,
                "voiceChannels": voice
            }));
        }
        out
    }

    fn members(&self, query: &str) -> Vec<Value> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for id in self.cache.guilds() {
            let Some(guild) = self.cache.guild(id) else {
                continue;
            };
            for (user, member) in &guild.members {
                let username = member.user.name.to_lowercase();
                let display = member.display_name().to_lowercase();
                if user.to_string() == query || username.contains(&query) || display.contains(&query) {
                    out.push(json!({
                        "id": user.to_string(),
                        "username": member.user.name,
                        "displayName": member.display_name(),
                        "guildId": guild.id.to_string(),
                        "guildName": guild.name
                    }));
                }
                if out.len() >= 20 {
                    return out;
                }
            }
        }
        out
    }

    fn operator(&self) -> Option<String> {
        self.operators.iter().next().cloned()
    }

    fn is_operator(&self, user_id: &str) -> bool {
        self.operators.contains(user_id)
    }

    async fn join_call(
        &self,
        guild_id: &str,
        channel_id: &str,
        user_id: &str,
    ) -> Result<String, String> {
        let guild = guild_id
            .parse::<GuildId>()
            .map_err(|_| "Invalid server ID.".to_string())?;
        let channel = channel_id
            .parse::<serenity::all::ChannelId>()
            .map_err(|_| "Invalid channel ID.".to_string())?;
        let user = user_id
            .parse::<serenity::all::UserId>()
            .map_err(|_| "Invalid user ID.".to_string())?;
        self.live
            .join_with_voice(&self.songbird, guild, user, channel)
            .await
            .map(|_| "Kiku joined the call.".to_string())
            .map_err(|error| error.message().to_string())
    }

    async fn leave_call(&self) -> Result<String, String> {
        self.live
            .leave()
            .await
            .map(|_| "Kiku left the call.".to_string())
            .map_err(|error| error.message().to_string())
    }
}

fn reply(content: impl Into<String>) -> CreateInteractionResponse {
    CreateInteractionResponse::Message(
        CreateInteractionResponseMessage::new()
            .content(content.into())
            .ephemeral(true),
    )
}

async fn user_channel(ctx: &Context, guild_id: GuildId, user_id: serenity::all::UserId) -> Option<ChannelId> {
    ctx.cache
        .guild(guild_id)
        .and_then(|guild| guild.voice_states.get(&user_id).and_then(|state| state.channel_id))
}

#[serenity::async_trait]
impl EventHandler for Bot {
    async fn ready(&self, ctx: Context, ready: Ready) {
        let commands: Vec<CreateCommand> = LiveCalls::commands();
        if let Err(error) = self.guild_id.set_commands(&ctx.http, commands).await {
            eprintln!("[Discord] Could not register commands: {error}");
        }
        println!("[Discord] Connected as {}", ready.user.name);
    }

    async fn interaction_create(&self, ctx: Context, interaction: Interaction) {
        let Interaction::Command(command) = interaction else {
            return;
        };
        let Some(guild_id) = command.guild_id else {
            let _ = command.create_response(&ctx.http, reply("Use this command inside a server.")).await;
            return;
        };

        let content = match command.data.name.as_str() {
            "join" => {
                let Some(channel_id) = user_channel(&ctx, guild_id, command.user.id).await else {
                    let _ = command
                        .create_response(&ctx.http, reply("Join a voice channel first, then use /join."))
                        .await;
                    return;
                };
                if let Err(error) = self.runtime.prepare_call().await {
                    let _ = command.create_response(&ctx.http, reply(error)).await;
                    return;
                }
                match self
                    .runtime
                    .live
                    .join(&ctx, guild_id, command.user.id, channel_id)
                    .await
                {
                    Ok(_) => "Kiku joined. Start talking — use /leave to stop.".to_string(),
                    Err(error) => error.message().to_string(),
                }
            }
            "leave" => {
                let owner = self.runtime.live.owner().await;
                if owner.is_some_and(|owner| owner != command.user.id)
                    && !self.runtime.live.is_operator(&command.user.id)
                {
                    "Only the caller or an operator can stop this call.".to_string()
                } else {
                    match self.runtime.live.leave().await {
                        Ok(_) => "Kiku left the call.".to_string(),
                        Err(error) => error.message().to_string(),
                    }
                }
            }
            "callstatus" => {
                let memory = command.data.options.iter().find_map(|option| match &option.value {
                    CommandDataOptionValue::Boolean(value) => Some(*value),
                    _ => None,
                });
                let mut prefix = String::new();
                if let Some(enabled) = memory {
                    match self.runtime.live.set_memory(command.user.id, enabled).await {
                        Ok(message) => prefix = format!("{message}\n"),
                        Err(error) => prefix = format!("{}\n", error.message()),
                    }
                }
                let status = self.runtime.live.status().await;
                let state = status.get("state").and_then(|value| value.as_str()).unwrap_or("idle");
                let participants = status
                    .get("participants")
                    .and_then(|value| value.as_array())
                    .map(|rows| rows.len())
                    .unwrap_or(0);
                let memory = self.runtime.live.memory_status(command.user.id).await;
                format!("{prefix}State: {state}\nParticipants: {participants}\nMemory: {memory}")
            }
            other => format!("Unknown command: {other}"),
        };

        if let Err(error) = command.create_response(&ctx.http, reply(content)).await {
            eprintln!("[Discord] Could not answer a command: {error}");
        }
    }

    async fn voice_state_update(&self, _ctx: Context, old: Option<VoiceState>, new: VoiceState) {
        let Some(guild_id) = new.guild_id else {
            return;
        };
        if guild_id != self.guild_id {
            return;
        }
        self.runtime
            .live
            .on_voice_state(
                guild_id,
                new.user_id,
                old.as_ref().and_then(|state| state.channel_id),
                new.channel_id,
                new.mute,
            )
            .await;
    }
}

pub fn intents() -> GatewayIntents {
    GatewayIntents::GUILDS | GatewayIntents::GUILD_VOICE_STATES | GatewayIntents::GUILD_MESSAGES
}