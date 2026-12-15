//! Entry point for the Rust runtime.
//!
//! Commands:
//! - `check` validate `.env`, tool paths and settings without connecting
//! - `run` connect to Discord and serve the live call commands

use std::collections::HashSet;
use std::path::PathBuf;
use std::process::ExitCode;

use kiku_bot::config::{load_config, NemotronDevice, VoiceEndpoint, VoiceSentence};
use kiku_bot::bridge::{BridgeConfig, ControlBridge};
use kiku_bot::discord::{Bot, SerenityDiscord};
use kiku_bot::runtime::{build, RuntimeOptions};
use kiku_bot::settings::power_settings;
use kiku_bot::tools::load_tools;
use serde_json::{json, Value};
use serenity::all::GuildId;
use songbird::SerenityInit;

fn root() -> PathBuf {
    let path = std::env::var_os("KIKU_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    std::fs::canonicalize(&path).unwrap_or(path)
}

fn endpoint(value: VoiceEndpoint) -> &'static str {
    match value {
        VoiceEndpoint::Standard => "standard",
        VoiceEndpoint::Continuation => "continuation",
        VoiceEndpoint::Cohere => "cohere",
    }
}

fn sentence(value: VoiceSentence) -> &'static str {
    match value {
        VoiceSentence::Sentence => "sentence",
        VoiceSentence::Clause => "clause",
    }
}

fn device(value: NemotronDevice) -> &'static str {
    match value {
        NemotronDevice::Auto => "auto",
        NemotronDevice::Cpu => "cpu",
        NemotronDevice::Cuda => "cuda",
    }
}

fn read_settings(data_dir: &std::path::Path) -> Value {
    std::fs::read_to_string(data_dir.join("control-settings.json"))
        .ok()
        .and_then(|body| serde_json::from_str(&body).ok())
        .unwrap_or_else(|| json!({}))
}

#[tokio::main]
async fn main() -> ExitCode {
    let command = std::env::args().nth(1).unwrap_or_else(|| "run".to_string());
    let root = root();
    let local = std::env::var("KIKU_LOCAL_HOST").as_deref() == Ok("1");

    let config = match load_config(&root, local || command == "setup") {
        Ok(config) => config,
        Err(error) => {
            eprintln!("[Start] {error}");
            return ExitCode::FAILURE;
        }
    };

    match command.as_str() {
        "check" => {
            let tools = match load_tools(&root) {
                Ok(tools) => tools,
                Err(error) => {
                    eprintln!("[Start] {error}");
                    return ExitCode::FAILURE;
                }
            };
            println!("Kiku Rust runtime {}", kiku_bot::VERSION);
            println!("root: {}", root.display());
            println!("guild: {}", config.guild.as_deref().unwrap_or("(local)"));
            println!("operators: {}", config.operators.len());
            println!("entry: rust runtime");
            println!("voice: {} / {}", endpoint(config.voice_endpoint), sentence(config.voice_sentence));
            println!("nerve draft: {}", config.nerve_draft);
            println!("nemotron device: {}", device(config.nemotron_device));
            println!("dialog mtp: {}", config.dialog_mtp);
            println!("sov-omni: {}", if config.sov_omni.is_some() { "configured" } else { "off" });
            println!("ffmpeg: {}", tools.ffmpeg);
            println!("python: {}", if tools.python.is_empty() { "(optional, missing)" } else { &tools.python });
            ExitCode::SUCCESS
        }
        "run" => {
            if local {
                eprintln!("[Start] The microphone-only runtime is not ready yet. Run Discord mode for now.");
                return ExitCode::FAILURE;
            }
            let Some(token) = config.token.clone() else {
                eprintln!("[Start] Missing DISCORD_TOKEN.");
                return ExitCode::FAILURE;
            };
            let Some(guild) = config.guild.clone() else {
                eprintln!("[Start] Missing DISCORD_GUILD_ID.");
                return ExitCode::FAILURE;
            };
            let Ok(guild_id) = guild.parse::<GuildId>() else {
                eprintln!("[Start] Invalid DISCORD_GUILD_ID.");
                return ExitCode::FAILURE;
            };
            let data_dir = root.join("data").join("companion-studio");
            let settings = power_settings(&read_settings(&data_dir), &json!({}));
            let language = settings
                .get("languageMode")
                .and_then(Value::as_str)
                .filter(|value| *value != "auto")
                .unwrap_or("en")
                .to_string();
            let listen_all = settings.get("listenAll").and_then(Value::as_bool).unwrap_or(true);
            let listen_user_ids: Vec<String> = settings
                .get("listenUserIds")
                .and_then(Value::as_array)
                .map(|rows| rows.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            let asr_model = std::env::var("HARU_ASR_MODEL")
                .ok()
                .or_else(|| settings.get("cascadeAsrModel").and_then(Value::as_str).map(str::to_string))
                .unwrap_or_else(|| "parakeet-tdt-0.6b-v3:q8_0".to_string());
            let asr_device = std::env::var("HARU_ASR_DEVICE").unwrap_or_else(|_| "cpu".to_string());
            let operators: HashSet<String> = config.operators.iter().cloned().collect();
            let operators_for_api = operators.clone();

            let bot_id = match kiku_bot::identity::resolve_bot_id(|| async {
                serenity::http::Http::new(&token)
                    .get_current_user()
                    .await
                    .map(|user| (user.id, user.bot))
                    .map_err(|_| ())
            })
            .await
            {
                Ok(id) => id,
                Err(kiku_bot::identity::IdentityError::NotBot) => {
                    eprintln!("[Start] DISCORD_TOKEN must belong to a bot.");
                    return ExitCode::FAILURE;
                }
                Err(kiku_bot::identity::IdentityError::Unavailable) => {
                    eprintln!("[Start] Could not identify the bot. Check DISCORD_TOKEN and the Discord connection.");
                    return ExitCode::FAILURE;
                }
            };
            let runtime = match build(RuntimeOptions {
                root: root.clone(),
                data_dir: data_dir.clone(),
                guild_id,
                bot_id,
                speech_exe: std::env::var("HARU_SPEECH_EXE").ok().map(PathBuf::from),
                operators,
                language,
                asr_model,
                asr_device,
                listen_all,
                listen_user_ids,
            })
            .await
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    eprintln!("[Start] Could not build the runtime: {error}");
                    return ExitCode::FAILURE;
                }
            };

            let voice_config = songbird::Config::default().decode_mode(
                songbird::driver::DecodeMode::Decode(songbird::driver::DecodeConfig::default()),
            );
            let mut client = match serenity::Client::builder(&token, kiku_bot::discord::intents())
                .event_handler(Bot { runtime: runtime.clone(), guild_id })
                .register_songbird_from_config(voice_config)
                .await
            {
                Ok(client) => client,
                Err(error) => {
                    eprintln!("[Discord] Could not create the client: {error}");
                    return ExitCode::FAILURE;
                }
            };
            let songbird = {
                let data = client.data.read().await;
                data.get::<songbird::SongbirdKey>().cloned()
            };
            let Some(songbird) = songbird else {
                eprintln!("[Control] The voice manager was not registered.");
                return ExitCode::FAILURE;
            };
            let source = std::sync::Arc::new(SerenityDiscord::new(
                client.cache.clone(),
                client.http.clone(),
                guild_id,
                operators_for_api,
                runtime.live.clone(),
                songbird,
            ));
            let host = std::sync::Arc::new(kiku_bot::api::Host::new(
                runtime.clone(),
                data_dir.clone(),
                guild.clone(),
                source,
            ));
            let _bridge = match ControlBridge::start(
                BridgeConfig::new(data_dir.clone()).with_routes(host.routes()),
            )
            .await
            {
                Ok(bridge) => bridge,
                Err(error) => {
                    eprintln!("[Control] Could not start the bridge: {error}");
                    return ExitCode::FAILURE;
                }
            };
            println!("[Control] Bridge on http://127.0.0.1:{}", _bridge.port());
            if let Err(error) = client.start().await {
                eprintln!("[Discord] {error}");
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        "setup" => {
            let args: Vec<String> = std::env::args().skip(2).collect();
            if args.first().map(String::as_str) == Some("drama3") {
                match kiku_bot::drama3_setup::parse_args(&root, &args[1..]) {
                    Ok(options) => match kiku_bot::drama3_setup::register(&root, &options) {
                        Ok(path) => {
                            println!("[Setup] Wrote {}", path.display());
                            ExitCode::SUCCESS
                        }
                        Err(error) => {
                            eprintln!("[Setup] {error}");
                            ExitCode::FAILURE
                        }
                    },
                    Err(error) => {
                        eprintln!("[Setup] {error}");
                        ExitCode::FAILURE
                    }
                }
            } else if args.first().map(String::as_str) == Some("migrate-brain") {
                let mut dry_run = false;
                let mut json = false;
                let mut data_dir = root.join("data").join("companion-studio");
                let mut db_path = None;
                let mut index = 0;
                while index < args.len() {
                    match args[index].as_str() {
                        "migrate-brain" => {}
                        "--dry-run" => dry_run = true,
                        "--json" => json = true,
                        "--data" => {
                            index += 1;
                            if let Some(value) = args.get(index) {
                                data_dir = PathBuf::from(value);
                            }
                        }
                        "--db" => {
                            index += 1;
                            db_path = args.get(index).map(PathBuf::from);
                        }
                        other => {
                            eprintln!("[Setup] Unknown migrate-brain option {other}.");
                            return ExitCode::FAILURE;
                        }
                    }
                    index += 1;
                }
                let options = kiku_bot::setup_helpers::migrate_brain::MigrationOptions {
                    data_dir,
                    db_path,
                    backup_dir: None,
                    schema_path: None,
                    dry_run,
                    now: kiku_bot::brain::now_ms(),
                };
                match kiku_bot::setup_helpers::migrate_brain::migrate(&options) {
                    Ok(report) => {
                        let value = report.to_value();
                        if json {
                            println!("{}", serde_json::to_string_pretty(&value).unwrap_or_default());
                        } else {
                            println!(
                                "{}: dry_run={} verified={} imported={}",
                                if report.ok { "ok" } else { "failed" },
                                report.dry_run,
                                report.verified,
                                report.stats.imported
                            );
                        }
                        ExitCode::SUCCESS
                    }
                    Err(error) => {
                        eprintln!("[Setup] {error}");
                        ExitCode::FAILURE
                    }
                }
            } else {
            let action = match kiku_bot::setup_helpers::nerve::parse_nerve_args(&args) {
                Ok(action) => action,
                Err(error) => {
                    eprintln!("[Setup] {error}");
                    return ExitCode::FAILURE;
                }
            };
            let data_dir = root.join("data").join("companion-studio");
            match action {
                kiku_bot::setup_helpers::nerve::NerveInvocation::Fresh => {
                    let env: std::collections::HashMap<String, String> = std::env::vars().collect();
                    println!(
                        "{}",
                        if kiku_bot::setup_helpers::nerve::fresh_cascade(&root, &env) {
                            "fresh"
                        } else {
                            "existing"
                        }
                    );
                    ExitCode::SUCCESS
                }
                kiku_bot::setup_helpers::nerve::NerveInvocation::Install => {
                    let models = kiku_bot::setup_helpers::nerve::nerve_models();
                    if let Err(error) = kiku_bot::setup_helpers::nerve::validate_models(&models) {
                        eprintln!("[Setup] {error}");
                        return ExitCode::FAILURE;
                    }
                    let mut manager_config =
                        kiku_bot::model_manager::ManagerConfig::new(root.clone());
                    manager_config.data_dir = data_dir.clone();
                    manager_config.hf_token =
                        std::env::var("HF_TOKEN").unwrap_or_default();
                    let manager = kiku_bot::model_manager::ModelManager::new(manager_config);
                    let available = manager.config().disk.free_bytes(&root).unwrap_or(0);
                    let plan = match kiku_bot::setup_helpers::nerve::install_plan(
                        &root,
                        &models,
                        available,
                    ) {
                        Ok(plan) => plan,
                        Err(error) => {
                            eprintln!("[Setup] {error}");
                            return ExitCode::FAILURE;
                        }
                    };
                    println!("[Setup] {} bytes needed; {} available.", plan.needed_bytes, available);
                    if !plan.enough_space {
                        eprintln!("[Setup] Not enough disk space for the Nerve model files.");
                        return ExitCode::FAILURE;
                    }
                    for model in &models {
                        println!(
                            "[Setup] Preparing {} from {} ({})",
                            model.label, model.repo, model.license
                        );
                        let last = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(u64::MAX));
                        let progress_last = last.clone();
                        let options = kiku_bot::model_manager::DownloadOptions {
                            on_progress: Some(std::sync::Arc::new(move |progress| {
                                let percent = progress
                                    .get("percent")
                                    .and_then(|value| value.as_f64())
                                    .map(|value| (value * 100.0).floor() as u64)
                                    .unwrap_or(0);
                                let previous = progress_last.load(std::sync::atomic::Ordering::Relaxed);
                                if percent > previous {
                                    progress_last.store(percent, std::sync::atomic::Ordering::Relaxed);
                                    println!("[Setup] {} {percent}%", progress.get("file").and_then(|value| value.as_str()).unwrap_or("model"));
                                }
                            })),
                            cancel: None,
                            hf_token: None,
                        };
                        let value = kiku_bot::setup_helpers::nerve::model_to_value(model);
                        if let Err(error) = manager.download_files(&value, &options).await {
                            eprintln!("[Setup] {}: {}", model.label, error.message());
                            return ExitCode::FAILURE;
                        }
                        if !manager.installed(&value) {
                            eprintln!("[Setup] Incomplete model files for {}", model.label);
                            return ExitCode::FAILURE;
                        }
                    }
                    ExitCode::SUCCESS
                }
            }
            }
        }
        "launch" => {
            let plan = match kiku_bot::launcher::plan_start(&root, local) {
                Ok(plan) => plan,
                Err(error) => {
                    eprintln!("[Start] {} ({})", error.message(), error.code());
                    return ExitCode::FAILURE;
                }
            };
            if let Err(error) = plan.validate() {
                eprintln!("[Start] {} ({})", error.message(), error.code());
                return ExitCode::FAILURE;
            }
            let log: kiku_bot::model_manager::LogSink = std::sync::Arc::new(|message| eprintln!("{message}"));
            let manager = plan.model_manager(log.clone());
            if plan.duplex() {
                let _ = plan.ensure_model(&manager, &log).await;
            }
            let mut started = match plan.spawn().await {
                Ok(started) => started,
                Err(error) => {
                    eprintln!("[Start] Could not start kiku-bot: {error}");
                    return ExitCode::FAILURE;
                }
            };
            let status = started.bot.wait();
            match status {
                Ok(status) if status.success() => ExitCode::SUCCESS,
                Ok(status) => {
                    eprintln!("[Start] kiku-bot exited with {status}.");
                    ExitCode::FAILURE
                }
                Err(error) => {
                    eprintln!("[Start] Could not wait for kiku-bot: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        other => {
            eprintln!("[Start] Unknown command {other:?}. Use check, launch or run.");
            ExitCode::FAILURE
        }
    }
}