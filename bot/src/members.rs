//! Cross-guild member search, ported from `src/members.js`.

use serenity::all::{Context, GuildId, UserId};
use serde_json::{json, Value};

fn snowflake(value: &str) -> bool {
    (17..=20).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn rank_of(row: &Value, query: &str) -> i32 {
    let id = row.get("id").and_then(Value::as_str).unwrap_or("");
    if id == query {
        return 0;
    }
    let needle = query.to_lowercase();
    let username = row.get("username").and_then(Value::as_str).unwrap_or("").to_lowercase();
    let display = row.get("displayName").and_then(Value::as_str).unwrap_or("").to_lowercase();
    if username.starts_with(&needle) || display.starts_with(&needle) {
        1
    } else {
        2
    }
}

fn matches(row: &Value, query: &str) -> bool {
    let needle = query.to_lowercase();
    let id = row.get("id").and_then(Value::as_str).unwrap_or("");
    let username = row.get("username").and_then(Value::as_str).unwrap_or("").to_lowercase();
    let display = row.get("displayName").and_then(Value::as_str).unwrap_or("").to_lowercase();
    id == query || username.contains(&needle) || display.contains(&needle)
}

fn entry(member: &serenity::all::Member, guild: &serenity::all::Guild) -> Value {
    let user = &member.user;
    let username = user.name.clone();
    let display_name = member
        .nick
        .clone()
        .or_else(|| user.global_name.clone())
        .unwrap_or_else(|| username.clone());
    json!({
        "id": user.id.to_string(),
        "username": username,
        "displayName": display_name,
        "guildId": guild.id.to_string(),
        "guildName": guild.name
    })
}

/// Search cached members first; fetch only guilds whose cache cannot answer.
pub async fn search_members(ctx: &Context, query: &str, limit: usize) -> Vec<Value> {
    let query = query.trim();
    if query.is_empty() {
        return Vec::new();
    }
    let cap = limit.clamp(1, 20);
    let mut rows: Vec<Value> = Vec::new();
    let mut seen = std::collections::HashSet::new();

    let guild_ids: Vec<GuildId> = ctx.cache.guilds();
    let guilds: Vec<_> = guild_ids.iter().filter_map(|id| ctx.cache.guild(*id)).collect();

    let collect = |member: &serenity::all::Member, guild: &serenity::all::Guild, rows: &mut Vec<Value>, seen: &mut std::collections::HashSet<String>| {
        let row = entry(member, guild);
        if !matches(&row, query) {
            return;
        }
        let key = format!("{}:{}", row["guildId"].as_str().unwrap_or(""), row["id"].as_str().unwrap_or(""));
        if seen.insert(key) {
            rows.push(row);
        }
    };

    for guild in &guilds {
        for member in guild.members.values() {
            collect(member, guild, &mut rows, &mut seen);
        }
    }

    for guild in &guilds {
        if rows.len() >= cap {
            break;
        }
        let cached = guild.members.len() as u64;
        let total = guild.member_count;
        if cached >= total && cached > 0 {
            continue;
        }
        if snowflake(query) {
            if let Ok(user_id) = query.parse::<UserId>() {
                if let Ok(member) = guild.id.member(&ctx.http, user_id).await {
                    collect(&member, guild, &mut rows, &mut seen);
                }
            }
        } else if let Ok(fetched) = guild.id.members(&ctx.http, Some(cap as u64), None).await {
            for member in fetched {
                collect(&member, guild, &mut rows, &mut seen);
            }
        }
    }

    rows.sort_by(|a, b| {
        rank_of(a, query)
            .cmp(&rank_of(b, query))
            .then_with(|| {
                a.get("displayName").and_then(Value::as_str).unwrap_or("")
                    .cmp(b.get("displayName").and_then(Value::as_str).unwrap_or(""))
            })
            .then_with(|| {
                a.get("guildName").and_then(Value::as_str).unwrap_or("")
                    .cmp(b.get("guildName").and_then(Value::as_str).unwrap_or(""))
            })
    });
    rows.truncate(cap);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, username: &str, display: &str) -> Value {
        json!({"id": id, "username": username, "displayName": display})
    }

    #[test]
    fn exact_id_outranks_prefixes() {
        let value = row("123456789012345678", "alex", "Alex");
        assert_eq!(rank_of(&value, "123456789012345678"), 0);
        assert_eq!(rank_of(&value, "al"), 1);
        assert_eq!(rank_of(&value, "ex"), 2);
    }

    #[test]
    fn matching_is_case_insensitive() {
        assert!(matches(&row("1", "Alex", "Alex"), "ale"));
        assert!(matches(&row("1", "Alex", "Alex"), "ALE"));
        assert!(!matches(&row("1", "Alex", "Alex"), "sam"));
    }
}