//! One Discord Gateway shard owned by Studio. No HTTP listener, file or token store.
mod identity;

use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{BufRead, Read, Write};
use std::time::Duration;
use tokio::sync::mpsc;
use twilight_gateway::{CloseFrame, ConfigBuilder, Intents, Message, Shard, ShardId, ShardState};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Login {
    token: String,
    shard_id: u32,
    shard_count: u32,
    intents: u64,
    large_threshold: u64,
}

impl Login {
    fn config(self) -> Result<(ShardId, ConfigBuilder), ()> {
        if self.token.trim().is_empty()
            || self.shard_id >= self.shard_count
            || !(50..=250).contains(&self.large_threshold)
        {
            return Err(());
        }
        let intents = Intents::from_bits(self.intents).ok_or(())?;
        Ok((
            ShardId::new(self.shard_id, self.shard_count),
            ConfigBuilder::new(self.token, intents).large_threshold(self.large_threshold),
        ))
    }
}

fn input(reader: impl BufRead, tx: mpsc::Sender<Vec<u8>>) {
    let mut reader = reader;
    loop {
        let mut line = Vec::new();
        if reader
            .by_ref()
            .take(65537)
            .read_until(b'\n', &mut line)
            .is_err()
            || line.len() > 65536
            || line.last() != Some(&b'\n')
            || tx.blocking_send(line).is_err()
        {
            return;
        }
    }
}

fn output(value: Value) -> Result<(), ()> {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{value}")
        .and_then(|_| out.flush())
        .map_err(|_| ())
}

// Studio controls presence, voice, member requests and soundboard requests.
// Twilight exclusively owns Identify, Resume, reconnects and heartbeats.
fn command(line: &[u8]) -> Result<String, ()> {
    let packet: Value = serde_json::from_slice(line).map_err(|_| ())?;
    if !matches!(packet["op"].as_u64(), Some(3 | 4 | 8 | 31)) || !packet["d"].is_object() {
        return Err(());
    }
    Ok(packet.to_string())
}

async fn event(text: &str, latency: Option<Duration>) -> Result<Option<Value>, ()> {
    let packet: Value = serde_json::from_str(text).map_err(|_| ())?;
    Ok(match packet["op"].as_u64() {
        Some(0) => {
            if packet["t"] == "READY" {
                let user = &packet["d"]["user"];
                identity::resolve_bot_id(|| async {
                    let id = user["id"].as_str().ok_or(())?.parse().map_err(|_| ())?;
                    Ok((id, user["bot"].as_bool().unwrap_or(false)))
                })
                .await
                .map_err(|_| ())?;
            }
            Some(json!({"packet":packet}))
        }
        Some(10) => Some(json!({"hello":true})),
        Some(11) => Some(json!({"latency":latency.unwrap_or_default().as_millis()})),
        _ => None,
    })
}

async fn run(
    mut shard: Shard,
    mut rx: mpsc::Receiver<Vec<u8>>,
    mut emit: impl FnMut(Value) -> Result<(), ()>,
) -> Result<(), ()> {
    loop {
        tokio::select! {
            line = rx.recv() => match line {
                Some(bytes) => shard.send(command(&bytes)?),
                None => {
                    shard.close(CloseFrame::NORMAL);
                    let _ = tokio::time::timeout(Duration::from_secs(1), shard.next()).await;
                    return Ok(());
                }
            },
            message = shard.next() => match message {
                Some(Ok(Message::Text(text))) => {
                    if let Some(value) = event(&text, shard.latency().average()).await? {
                        emit(value)?;
                    }
                }
                Some(Ok(Message::Close(frame))) => {
                    emit(json!({"closed":frame.map_or(1006, |f| f.code)}))?;
                    if shard.state() == ShardState::FatallyClosed { return Err(()); }
                }
                Some(Err(_)) => {
                    if shard.state() == ShardState::FatallyClosed { return Err(()); }
                }
                None => return Err(()),
            }
        }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), ()> {
    if std::env::args().nth(1).as_deref() != Some("--studio-gateway-v1") {
        return Err(());
    }
    let (tx, mut rx) = mpsc::channel(32);
    std::thread::spawn(move || input(std::io::stdin().lock(), tx));
    output(json!({"protocol":1}))?;
    let login: Login = serde_json::from_slice(&rx.recv().await.ok_or(())?).map_err(|_| ())?;
    let (id, builder) = login.config()?;
    run(Shard::with_config(id, builder.build()), rx, output).await
}

#[cfg(test)]
mod tests;
