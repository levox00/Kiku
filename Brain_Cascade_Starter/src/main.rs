use anyhow::{bail, Context, Result};
use brain_cascade::{
    process_once,
    service::{Service, ServiceConfig},
    LocalLlama, Store, StudioExtractor, Utterance,
};
use std::{env, fs, thread, time::Duration};

fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter()
        .position(|s| s == name)
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

fn main() -> Result<()> {
    let a: Vec<String> = env::args().skip(1).collect();
    let get = |i: usize| a.get(i).map(String::as_str).context("missing argument");
    let db_path = get(0)?;
    let command = get(1)?;
    if command == "serve" {
        let mut cfg = ServiceConfig::new(db_path);
        if let Some(port) = flag(&a, "--port") {
            cfg.bind
                .set_port(port.parse().context("--port must be a number")?);
        }
        if let Some(token) = flag(&a, "--token") {
            cfg.api_token = Some(token.to_string());
        }
        if let Some(ms) = flag(&a, "--tick-ms") {
            cfg.tick = Duration::from_millis(ms.parse().context("--tick-ms")?);
        }
        if a.iter().any(|s| s == "--no-scheduler") {
            cfg.scheduler_enabled = false;
        }
        let running = if let Ok(key) = env::var("KIKU_EXTRACT_KEY") {
            let local = LocalLlama {
                port: cfg.brain_port,
                timeout: cfg.brain_timeout,
            };
            Service::start_with(
                cfg,
                Some(std::sync::Arc::new(StudioExtractor { local, key })),
            )?
        } else {
            Service::start(cfg)?
        };
        println!("brain service listening on http://{}", running.addr());
        loop {
            thread::sleep(Duration::from_secs(3600));
        }
    }
    if command == "backup" {
        let store = Store::open(db_path)?;
        store.backup_to(get(2)?)?;
        return Ok(());
    }
    let mut s = Store::open(db_path)?;
    match command {
        "init" => {}
        "grant" => s.grant(get(2)?, get(3)?, get(4)?)?,
        "revoke" => s.revoke(get(2)?, get(3)?)?,
        "ingest" => {
            let u: Utterance = serde_json::from_str(&fs::read_to_string(get(2)?)?)?;
            println!("{}", s.ingest(&u)?);
        }
        "process" => {
            let model = LocalLlama {
                port: 8082,
                timeout: Duration::from_secs(120),
            };
            println!(
                "{}",
                serde_json::to_string_pretty(&process_once(&mut s, &model, get(2)?, get(3)?)?)?
            );
        }
        "pending" => println!("{}", serde_json::to_string_pretty(&s.pending_sessions()?)?),
        "approve" => s.approve(get(2)?, get(3)?.parse()?)?,
        "snapshot" => println!(
            "{}",
            serde_json::to_string_pretty(&s.snapshot(get(2)?, &[get(3)?.into()])?)?
        ),
        "events" => println!(
            "{}",
            serde_json::to_string_pretty(&s.events_after(
                get(2)?,
                &[get(3)?.into()],
                get(4)?.parse()?
            )?)?
        ),
        "search" => println!(
            "{}",
            serde_json::to_string_pretty(&s.retrieve(get(2)?, &[get(3)?.into()], get(4)?, 10)?)?
        ),
        "prune" => {
            let days: i64 = get(2)?.parse().context("prune <days>")?;
            let before = brain_cascade::now_ms() - days * 24 * 60 * 60 * 1000;
            let report = s.prune(Some(before), None, true, false)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        _ => bail!(
            "commands: init/grant/revoke/ingest/process/pending/approve/snapshot/events/search/prune/backup/serve"
        ),
    };
    Ok(())
}
