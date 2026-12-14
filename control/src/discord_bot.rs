//! Local Discord onboarding. Only the installed helper reads the bot token.
//! Launch progress and the authenticated gateway status are separate signals.
use super::{State, Tab, TextEdit, Tx, bridge};
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use zeroize::Zeroizing;

type Response = Result<Value, String>;

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Inspect,
    Save,
    Resolve,
    Auto,
    Stop,
}

struct Launch {
    key: String,
    progress: Receiver<String>,
    stopping: bool,
}

pub(super) struct Bot {
    pub(super) token: TextEdit,
    pub(super) guild_id: TextEdit,
    pub(super) available: bool,
    pub(super) has_token: bool,
    pub(super) auto_start: bool,
    pub(super) dialog: bool,
    pub(super) skipped: bool,
    pub(super) busy: bool,
    pub(super) ready: bool,
    pub(super) managed: bool,
    pub(super) starting: bool,
    pub(super) local_only: bool,
    restart_discord: bool,
    pub(super) status: String,
    pub(super) detail: String,
    pub(super) failed: bool,
    root: Option<PathBuf>,
    guild: String,
    job: Option<(Action, JoinHandle<Response>)>,
    launch: Option<Launch>,
    probe: Option<JoinHandle<Response>>,
    next_probe: f64,
    focus: bool,
    manual_host: bool,
}

impl Default for Bot {
    fn default() -> Self {
        Self {
            token: TextEdit::new("").secure(),
            guild_id: TextEdit::new(""),
            available: true,
            has_token: false,
            auto_start: true,
            dialog: false,
            skipped: false,
            busy: false,
            ready: false,
            managed: false,
            starting: false,
            local_only: false,
            restart_discord: false,
            status: "Offline".into(),
            detail: String::new(),
            failed: false,
            root: None,
            guild: String::new(),
            job: None,
            launch: None,
            probe: None,
            next_probe: 0.0,
            focus: false,
            manual_host: false,
        }
    }
}

pub(super) fn install_root() -> Option<PathBuf> {
    // Resolve only the installed tree beside control/target/{debug,release}.
    // A shortcut's working directory must never choose a script to execute.
    let exe = std::env::current_exe().ok()?;
    let control = exe.parent()?.parent()?.parent()?;
    let root = control.parent()?;
    (control.file_name()? == "control"
        && root.join("setup/start.ps1").is_file()
        && root.join("setup/studio-discord.mjs").is_file())
    .then(|| root.to_owned())
}

pub(super) fn interactive() -> bool {
    !cfg!(test)
        && std::env::args_os().len() == 1
        && [
            "HARU_CONTROL_URL",
            "HARU_CONTROL_TOKEN",
            "HARU_CONTROL_TOKEN_FILE",
            "HARU_CONTROL_PORT",
        ]
        .iter()
        .all(|k| std::env::var_os(k).is_none())
}

pub(super) fn prepare_directory() {
    if interactive()
        && let Some(root) = install_root()
    {
        let _ = std::env::set_current_dir(root);
    }
}

pub(super) fn init(s: &mut State) {
    let b = &mut s.discord;
    if !interactive() || s.brain_ui.dev {
        b.available = false;
        b.status = "External".into();
        b.detail = "Local startup is disabled for previews and custom bridge connections.".into();
        return;
    }
    b.root = install_root().filter(|root| std::env::current_dir().as_ref().ok() == Some(root));
    if b.root.is_none() {
        b.available = false;
        b.fail("tools");
        return;
    }
    b.status = "Checking setup".into();
    s.local.load();
    b.run(Action::Inspect);
}

pub(super) fn hidden(exe: &Path, root: &Path) -> Command {
    let mut command = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    for key in [
        "NODE_OPTIONS",
        "NODE_DEBUG",
        "NODE_PATH",
        "DISCORD_TOKEN",
        "KIKU_STUDIO_SESSION",
        "KIKU_STUDIO_PARENT",
    ] {
        command.env_remove(key);
    }
    command
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command
}

pub(super) fn node_command(root: &Path) -> Result<Command, String> {
    let tools = std::fs::read_to_string(root.join("setup/tools.json")).map_err(|_| "tools")?;
    let tools: Value =
        serde_json::from_str(tools.trim_start_matches('\u{feff}')).map_err(|_| "tools")?;
    let node = Path::new(tools["node"].as_str().ok_or("tools")?);
    if !node.is_absolute() || !node.is_file() {
        return Err("tools".into());
    }
    Ok(hidden(node, root))
}

pub(super) fn configure(root: &Path, bytes: Zeroizing<Vec<u8>>) -> Response {
    let mut child = node_command(root)?
        .arg(root.join("setup/studio-discord.mjs"))
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|_| "tools")?;
    let sent = child.stdin.take().unwrap().write_all(&bytes);
    drop(bytes);
    let output = child.wait_with_output().map_err(|_| "tools")?;
    if sent.is_err() || !output.status.success() {
        return Err("tools".into());
    }
    let v: Value = serde_json::from_slice(&output.stdout).map_err(|_| "config-error")?;
    if v["ok"] != true {
        return Err(v["error"].as_str().unwrap_or("config-error").into());
    }
    Ok(v)
}

fn launch(root: PathBuf, local: bool) -> Result<Launch, &'static str> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| "startup")?;
    let key = format!("{:032x}", u128::from_be_bytes(bytes));
    let session = key.clone();
    let (tx, progress) = mpsc::channel();
    thread::spawn(move || {
        let run = || -> Result<(), &'static str> {
            // Fixtures never touch a running user's localhost bridge.
            if !cfg!(test)
                && std::net::TcpStream::connect_timeout(
                    &([127, 0, 0, 1], 8765).into(),
                    Duration::from_millis(300),
                )
                .is_ok()
            {
                return Err("port");
            }
            let shell = PathBuf::from(std::env::var_os("SystemRoot").ok_or("tools")?)
                .join("System32/WindowsPowerShell/v1.0/powershell.exe");
            let mut child = hidden(&shell, &root)
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-WindowStyle",
                    "Hidden",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-File",
                ])
                .arg(root.join("setup/start.ps1"))
                .env("KIKU_LOCAL_HOST", if local { "1" } else { "0" })
                .env("KIKU_STUDIO_SESSION", session)
                .env("KIKU_STUDIO_PARENT", std::process::id().to_string())
                .spawn()
                .map_err(|_| "tools")?;
            for line in BufReader::new(child.stdout.take().unwrap())
                .lines()
                .map_while(Result::ok)
            {
                if let Some(code) = line.trim().strip_prefix("KIKU_STUDIO_STATUS=")
                    && code.len() <= 20
                    && code.bytes().all(|b| b.is_ascii_lowercase())
                {
                    let _ = tx.send(code.into());
                }
            }
            let _ = child.wait();
            Ok(())
        };
        if let Err(code) = run() {
            let _ = tx.send(format!("failed{code}"));
        }
    });
    Ok(Launch {
        key,
        progress,
        stopping: false,
    })
}

impl Bot {
    fn run(&mut self, action: Action) {
        let Some(root) = self.root.clone() else {
            return;
        };
        if self.busy || !self.available {
            return;
        }
        self.failed = false;
        self.busy = true;
        self.probe = None;
        let job = if action == Action::Stop {
            let session = self.launch.as_ref().unwrap().key.clone();
            thread::spawn(move || bridge::stop_discord(&session))
        } else {
            // Serialize borrowed fields directly into a wipe-on-drop stdin buffer.
            let mut bytes = Zeroizing::new(Vec::with_capacity(4096));
            match action {
                Action::Inspect => bytes.extend(br#"{"action":"inspect"}"#),
                Action::Resolve => bytes.extend(br#"{"action":"resolve"}"#),
                Action::Auto => write!(
                    bytes,
                    r#"{{"action":"auto","autoStart":{}}}"#,
                    !self.auto_start
                )
                .unwrap(),
                Action::Save => {
                    bytes.extend(br#"{"action":"save","token":"#);
                    serde_json::to_writer(&mut *bytes, self.token.text.trim()).unwrap();
                    bytes.extend(br#","guildId":"#);
                    serde_json::to_writer(&mut *bytes, self.guild_id.text.trim()).unwrap();
                    write!(bytes, r#","autoStart":{}}}"#, self.auto_start).unwrap();
                }
                Action::Stop => unreachable!(),
            }
            thread::spawn(move || configure(&root, bytes))
        };
        self.job = Some((action, job));
    }

    fn fail(&mut self, code: &str) {
        self.failed = true;
        self.starting = false;
        if !self.ready {
            self.status = "Needs attention".into();
        }
        self.detail = match code {
            "missing-token" => "Enter the token from your application's Bot page.",
            "invalid-token" | "token" => "Check the bot token in the Discord Developer Portal and try again.",
            "invalid-guild" | "multiple-guilds" => "Enter the numeric server ID to choose where to register commands.",
            "no-guilds" => "Invite the bot to your Discord server, then try again.",
            "guild-unavailable" | "guild" => "Check the server ID and make sure the bot can access that server and register commands.",
            "intents" => "Check the privileged gateway intents on the Bot page in the Discord Developer Portal.",
            "rate-limited" => "Discord is limiting requests. Wait a moment and try again.",
            "network" | "discord-unavailable" => "Discord is unavailable. Check your internet connection and try again.",
            "config-changed" => "The settings file changed or is being edited. Reopen setup before retrying.",
            "config" | "config-error" => "Check the local .env file, its format and write permissions.",
            "tools" => "Run INSTALL.cmd in the Kiku folder, then reopen Studio.",
            "runtime" => "Could not prepare speech.cpp. Run START.cmd to check the download and installation.",
            "gpu" => "Check the Vulkan runtime and graphics driver, then try again.",
            "custom" => "This installation uses a custom BOT_ENTRY. Start it manually with START.cmd.",
            "locked" => "Another launcher is running. Studio will connect when it is ready.",
            "port" => "Local port 8765 is already in use. Check the running host.",
            "busy" => "Finish the active call or background task before stopping the bot.",
            "not_owned" => "Only the Studio window that started this bot can stop it.",
            _ if self.local_only => "The local voice service stopped. Check the installation and try Prepare voice again.",
            _ => "The bot stopped unexpectedly. Run START.cmd to check startup diagnostics.",
        }.into();
    }

    fn reset_form(&mut self) {
        self.token = TextEdit::new("").secure();
        self.guild_id = TextEdit::new(&self.guild);
    }

    fn show(&mut self) {
        self.reset_form();
        self.dialog = true;
        self.skipped = false;
        self.focus = true;
    }

    fn connect(&mut self, offline: bool) {
        if self.busy || self.starting || self.ready || self.root.is_none() || !self.available {
            return;
        }
        if !self.has_token {
            self.show();
            return;
        }
        if !offline || self.launch.is_some() {
            self.next_probe = 0.0;
            self.detail = "Checking the running local host…".into();
            return;
        }
        self.skipped = false;
        self.failed = false;
        if self.guild.is_empty() {
            if !self.auto_start {
                self.show();
                return;
            }
            self.status = "Checking server".into();
            self.detail = "Looking for the bot’s Discord server…".into();
            self.starting = true;
            self.run(Action::Resolve);
            return;
        }
        self.launch_host(false);
    }

    fn launch_host(&mut self, local: bool) {
        self.local_only = local;
        self.skipped = false;
        self.starting = true;
        self.failed = false;
        self.status = "Starting".into();
        self.detail = "Checking the local installation…".into();
        match launch(self.root.clone().unwrap(), local) {
            Ok(proc) => self.launch = Some(proc),
            Err(code) => self.fail(code),
        }
    }

    fn complete(&mut self, action: Action, result: Response, offline: bool) {
        self.busy = false;
        if action == Action::Resolve {
            self.starting = false;
        }
        let v = match result {
            Err(code) => {
                self.fail(&code);
                if action == Action::Inspect && code == "tools" {
                    self.available = false;
                    self.show();
                }
                if action == Action::Resolve {
                    self.show();
                }
                if action == Action::Save {
                    self.focus = true;
                }
                return;
            }
            Ok(v) => v,
        };
        if action == Action::Stop {
            if let Some(child) = &mut self.launch {
                child.stopping = true;
            } else {
                self.stopped();
                return;
            }
            self.ready = false;
            self.starting = true;
            self.status = "Stopping".into();
            self.detail = "Waiting for the local host to exit…".into();
            return;
        }
        self.has_token = v["hasToken"] == true;
        self.auto_start = v["autoStart"] != false;
        self.guild = v["guildId"].as_str().unwrap_or_default().into();
        self.reset_form();
        self.dialog = false;
        self.detail.clear();
        if v["custom"] == true {
            self.available = false;
            self.status = "Custom host".into();
            self.detail = "Start your custom BOT_ENTRY manually with START.cmd.".into();
            return;
        }
        if !self.ready {
            self.status = "Offline".into();
        }
        if action == Action::Auto {
            self.detail = "Startup preference saved for the next time you open Studio.".into();
        } else if self.ready || !offline {
            self.next_probe = 0.0;
            if action == Action::Save {
                self.detail = "Saved. Changes apply when the bot next starts.".into();
            }
        } else if action == Action::Save || self.auto_start {
            self.connect(offline);
        } else {
            self.detail = "Automatic startup is off.".into();
        }
    }

    fn progress(&mut self, code: &str) {
        if matches!(code, "token" | "guild") && !self.dialog {
            self.fail(code);
            self.show();
            return;
        }
        if code == "stopping"
            && let Some(proc) = &mut self.launch
        {
            proc.stopping = true;
        }
        if let Some(failure) = code.strip_prefix("failed") {
            self.fail(failure);
            return;
        }
        if self.ready && code == "ready" {
            return;
        }
        self.detail = match code {
            "tools" => "Checking installed tools…",
            "config" => "Checking local settings…",
            "runtime" => "Preparing speech.cpp. The first download may take a few minutes.",
            "gpu" => "Checking Vulkan devices…",
            "starting" => "Preparing the local model and Brain service…",
            "login" => "Signing in to Discord…",
            "registering" => "Registering server commands…",
            "ready" if self.local_only => "Checking the local voice service…",
            "ready" => "Confirming the Discord connection…",
            "stopping" => "Disconnecting from Discord…",
            _ => {
                self.fail(code);
                return;
            }
        }
        .into();
    }

    fn stopped(&mut self) {
        self.failed = false;
        self.starting = false;
        self.ready = false;
        self.status = "Offline".into();
        self.detail = "Bot stopped.".into();
    }

    fn check_child(&mut self) -> bool {
        let mut changed = false;
        while let Some(child) = &self.launch {
            match child.progress.try_recv() {
                Ok(code) => {
                    self.progress(&code);
                    changed = true;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    let stopped = child.stopping;
                    self.launch = None;
                    self.probe = None;
                    self.managed = false;
                    self.ready = false;
                    self.starting = false;
                    if stopped {
                        self.stopped();
                        if std::mem::take(&mut self.restart_discord) {
                            self.local_only = false;
                            self.connect(true);
                        }
                    } else if !self.failed && !self.skipped {
                        self.fail("startup");
                    }
                    return true;
                }
            }
        }
        changed
    }

    fn status(&mut self, v: Value) {
        if self.launch.as_ref().is_some_and(|p| p.stopping) || self.dialog {
            return;
        }
        self.managed = self.launch.is_some() && v["owned"] == true;
        self.local_only = v["localOnly"] == true;
        self.manual_host = v["managed"] == false;
        let ready = v["ready"] == true;
        if ready && !self.ready {
            self.failed = false;
            self.skipped = false;
            self.detail.clear();
        }
        self.ready = ready;
        self.starting = !ready;
        self.status = if ready && self.local_only {
            "Local mode"
        } else if ready {
            "Online"
        } else {
            match v["phase"].as_str() {
                Some("reconnecting") => "Reconnecting",
                Some("stopping") => "Stopping",
                _ => "Starting",
            }
        }
        .into();
    }
}

pub(super) fn open(s: &mut State) {
    if s.discord.busy || s.discord.starting || !s.discord.available {
        return;
    }
    s.dropdown = None;
    s.discord.show();
}

pub(super) fn later(s: &mut State) {
    let b = &mut s.discord;
    if b.busy {
        return;
    }
    b.reset_form();
    b.focus = false;
    b.dialog = false;
    if !b.available {
        return;
    }
    b.failed = false;
    b.skipped = !b.ready;
    b.detail.clear();
    if !b.ready {
        b.status = "Offline".into();
    }
    if !b.has_token && !s.joined {
        s.local.selected = true;
        s.local.remembered = true;
        if !s.brain_ui.dev && b.root.is_some() {
            s.local.save();
            start_local(s);
            if s.tab == super::Tab::Overview {
                super::Destination::Page(super::Tab::Call).visit(s);
            }
        }
    }
}

pub(super) fn start_local(s: &mut State) {
    let b = &mut s.discord;
    if s.offline
        && !s.joined
        && b.available
        && b.root.is_some()
        && b.launch.is_none()
        && !b.busy
        && !b.starting
        && !b.ready
    {
        b.launch_host(true);
    }
}

pub(super) fn reconnect(s: &mut State) {
    if s.discord.ready && s.discord.managed && !s.joined && !s.discord.busy {
        s.discord.restart_discord = true;
        stop(s);
    } else if s.offline {
        s.discord.local_only = false;
        s.local.selected = false;
        start(s);
    } else {
        s.notices =
            vec!["Restart Studio to connect Discord after the current operation finishes.".into()];
    }
}

pub(super) fn save(s: &mut State) {
    let b = &mut s.discord;
    if !b.dialog || b.busy {
        return;
    }
    if b.token.text.trim().len() > 512 {
        b.fail("invalid-token");
        return;
    }
    if b.guild_id.text.trim().len() > 20 {
        b.fail("invalid-guild");
        return;
    }
    b.detail = "Checking the bot and server with Discord…".into();
    b.run(Action::Save);
}

pub(super) fn toggle(s: &mut State) {
    if !s.discord.starting {
        s.discord.run(Action::Auto);
    }
}

pub(super) fn start(s: &mut State) {
    s.discord.connect(s.offline);
}

pub(super) fn stop(s: &mut State) {
    let b = &mut s.discord;
    if b.managed && b.ready && b.launch.is_some() {
        b.run(Action::Stop);
    }
}

// The host atomically refuses shutdown during a call, action or model job.
pub(super) fn stop_for_update(s: &mut State) -> bool {
    if let Some(proc) = &mut s.discord.launch {
        if !s.discord.managed || !s.discord.ready || proc.stopping {
            return false;
        }
        if bridge::stop_discord(&proc.key).is_ok_and(|v| v["stopping"] == true) {
            proc.stopping = true;
            return true;
        }
        return false;
    }
    s.offline
}

pub(super) fn close(s: &State) {
    if s.local.active {
        let _ = bridge::post(
            "/api/call/local/end",
            &serde_json::json!({"pid":std::process::id()}),
        );
    }
    if let Some(child) = &s.discord.launch {
        if !child.stopping {
            let _ = bridge::stop_discord(&child.key);
        }
    } else if s.discord.manual_host && !s.offline {
        // Keep the existing VRAM release for standalone START.cmd only.
        bridge::unload_on_close();
    }
}

pub(super) fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let b = &mut s.discord;
    if b.root.is_none() || !b.available {
        return false;
    }
    let was_ready = b.ready;
    // Let Stop mark its own launcher before handling the process exit.
    let stopping = b
        .job
        .as_ref()
        .is_some_and(|(action, _)| *action == Action::Stop);
    let restarting = b.restart_discord;
    let mut changed = !stopping && b.check_child();
    if restarting && !b.restart_discord && !s.joined {
        s.local.selected = false;
    }
    if b.job.as_ref().is_some_and(|(_, job)| job.is_finished()) {
        let (action, job) = b.job.take().unwrap();
        let result = job.join().unwrap_or_else(|_| Err("config-error".into()));
        let ok = result.is_ok();
        b.complete(action, result, s.offline);
        if ok && action == Action::Inspect && !b.has_token && !s.joined && b.available && s.offline
        {
            s.local.selected = true;
            if s.local.remembered || !b.auto_start {
                b.dialog = false;
                b.launch_host(true);
            }
        }
        if ok && action == Action::Save && b.has_token && !s.joined {
            if b.local_only && b.ready && b.managed {
                b.restart_discord = true;
                b.run(Action::Stop);
            } else if !b.local_only {
                s.local.selected = false;
            }
        }
        if !ok && action == Action::Stop {
            b.restart_discord = false;
        }
        changed = true;
    }
    if b.focus && b.dialog {
        b.focus = false;
        tx.focus(
            if b.has_token && b.guild.is_empty() {
                "discord-guild-id"
            } else {
                "discord-token"
            },
            true,
        );
    }
    if s.offline {
        b.manual_host = false;
        b.probe = None;
        if b.ready || (b.starting && b.launch.is_none() && !b.busy) {
            b.ready = false;
            b.managed = false;
            b.starting = b.launch.is_some();
            b.status = "Offline".into();
            changed = true;
        }
    } else if !b.busy && !b.dialog {
        if b.probe.as_ref().is_some_and(|p| p.is_finished()) {
            match b.probe.take().unwrap().join() {
                Ok(Ok(v)) if v["ok"] == true => b.status(v),
                _ if b.launch.as_ref().is_some_and(|child| child.stopping) => {}
                _ => {
                    b.ready = false;
                    b.failed = true;
                    b.starting = b.launch.is_some();
                    b.status = "Local host".into();
                    b.detail =
                        "Unable to verify Discord. Check the running host and local bridge.".into();
                }
            }
            changed = true;
        }
        if b.probe.is_none() && now >= b.next_probe {
            let key = b.launch.as_ref().map(|p| p.key.clone());
            b.probe = Some(thread::spawn(move || {
                bridge::discord_status(key.as_deref())
            }));
            b.next_probe = now + if b.ready { 5.0 } else { 1.0 };
        }
    }
    if b.busy || b.starting || b.probe.is_some() {
        tx.wake_after(Duration::from_millis(100));
    }
    if !was_ready && b.ready {
        if !s.joined && b.local_only {
            s.local.selected = true;
        }
        super::refresh_servers(s);
        match s.tab {
            Tab::Moderation if !s.integrations.safety => super::moderation::refresh(s),
            tab if tab == Tab::Moderation || super::integrations::page_id(tab).is_some() => {
                super::integrations::refresh(s)
            }
            _ => {}
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn config(token: bool, auto: bool) -> Response {
        Ok(json!({"ok":true,"hasToken":token,"autoStart":auto,"guildId":"10000000000000001"}))
    }

    fn example() -> Bot {
        // A nonempty root only enables the state machine. No launch or helper
        // may be spawned by these fixtures.
        Bot {
            root: Some(PathBuf::from("fixture-only")),
            ..Bot::default()
        }
    }

    #[test]
    fn missing_credentials_prompt_only_when_automatic_and_offline() {
        for (auto, offline) in [(true, true), (false, true), (true, false)] {
            let mut bot = example();
            bot.complete(Action::Inspect, config(false, auto), offline);
            assert_eq!(bot.dialog, auto && offline);
            assert!(bot.launch.is_none() && bot.job.is_none());
            assert!(bot.token.text.is_empty() && bot.token.is_secure());
        }
    }

    #[test]
    fn running_and_custom_hosts_and_disabled_autostart_never_launch() {
        let mut bot = example();
        bot.complete(Action::Inspect, config(true, true), false);
        assert!(bot.launch.is_none() && !bot.dialog);
        bot.status(json!({"managed":false,"owned":false,"ready":true}));
        assert!(bot.ready && !bot.managed && bot.manual_host);
        bot.token = TextEdit::new("test-draft").secure();
        bot.complete(Action::Save, config(true, true), false);
        assert!(bot.ready && bot.launch.is_none() && bot.token.text.is_empty());
        assert!(bot.detail.contains("next starts"));
        let mut bot = example();
        bot.complete(Action::Inspect, config(true, false), true);
        assert!(!bot.auto_start && bot.launch.is_none() && !bot.dialog);
        bot.complete(
            Action::Inspect,
            Ok(json!({"custom":true,"hasToken":true})),
            true,
        );
        assert!(!bot.available && bot.launch.is_none() && bot.job.is_none());
    }

    #[test]
    fn failed_validation_keeps_the_masked_draft_and_never_renders_raw_errors() {
        let mut bot = example();
        bot.show();
        bot.token = TextEdit::new("secret-fixture").secure();
        bot.complete(Action::Save, Err("server said secret-fixture".into()), true);
        assert!(bot.failed && bot.dialog && bot.token.is_secure());
        assert!(!bot.detail.contains("secret-fixture"));
        assert!(!bot.busy && !bot.has_token && bot.launch.is_none());
        bot.complete(Action::Resolve, Err("multiple-guilds".into()), true);
        assert!(bot.dialog && bot.detail.contains("server ID") && bot.token.text.is_empty());
    }

    #[test]
    fn online_requires_authenticated_confirmation_and_stop_is_race_safe() {
        let (tx, progress) = mpsc::channel();
        let mut bot = example();
        bot.launch = Some(Launch {
            key: "synthetic".into(),
            progress,
            stopping: false,
        });
        bot.starting = true;
        tx.send("ready".into()).unwrap();
        assert!(bot.check_child() && !bot.ready);
        bot.status(json!({"ready":true,"owned":true,"managed":true}));
        assert!(bot.ready && bot.managed && !bot.starting);
        bot.complete(Action::Stop, Err("busy".into()), false);
        assert!(bot.ready && bot.detail.contains("call"));
        bot.status(json!({"ready":false,"owned":true,"phase":"reconnecting"}));
        assert!(!bot.ready && bot.starting && bot.status == "Reconnecting");
        tx.send("stopping".into()).unwrap();
        drop(tx);
        assert!(bot.check_child());
        bot.complete(Action::Stop, Ok(json!({"stopping":true})), true);
        assert!(!bot.ready && !bot.failed && !bot.starting && bot.launch.is_none());
    }

    #[test]
    fn launcher_failures_show_what_to_fix_without_raw_diagnostics() {
        let mut bot = example();
        bot.progress("failedgpu");
        assert!(bot.failed && bot.detail.contains("Vulkan"));
        bot.progress("failedtools");
        assert!(bot.failed && bot.detail.contains("INSTALL.cmd"));
        bot.progress("intents");
        assert!(bot.failed && bot.detail.contains("intents"));
        bot.progress("token");
        assert!(bot.dialog && bot.failed && bot.detail.contains("bot token"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_setup_and_next_start_use_the_installed_helper_and_hidden_launcher() {
        use std::fs;

        fn finish(bot: &mut Bot) {
            let (action, job) = bot.job.take().unwrap();
            bot.complete(action, job.join().unwrap(), true);
        }
        fn check_launch(bot: &mut Bot) {
            assert!(bot.starting && !bot.dialog && !bot.ready);
            let rx = &bot.launch.as_ref().unwrap().progress;
            assert_eq!(rx.recv_timeout(Duration::from_secs(10)).unwrap(), "login");
            assert_eq!(rx.recv_timeout(Duration::from_secs(10)).unwrap(), "ready");
            assert!(matches!(
                rx.recv_timeout(Duration::from_secs(10)),
                Err(mpsc::RecvTimeoutError::Disconnected)
            ));
        }
        let node = Command::new("node")
            .args(["-p", "process.execPath"])
            .output()
            .unwrap();
        let node = String::from_utf8(node.stdout).unwrap();
        let root =
            std::env::temp_dir().join(format!("Studio fixture {}", getrandom::u64().unwrap()));
        fs::create_dir(&root).unwrap();
        let setup = root.join("setup");
        fs::create_dir(&setup).unwrap();
        fs::write(
            setup.join("tools.json"),
            format!("\u{feff}{}", json!({"node":node.trim()})),
        )
        .unwrap();
        // Exercise the real stdin protocol with network access replaced before
        // the CLI evaluates. No actual config, token, GPU or host is involved.
        fs::create_dir_all(root.join("src/models")).unwrap();
        fs::write(
            root.join("src/models/api-tts.js"),
            include_str!("../../src/models/api-tts.js"),
        ).unwrap();
        fs::write(
            root.join("src/models/speech-catalog.js"),
            include_str!("../../src/models/speech-catalog.js"),
        ).unwrap();
        fs::write(
            root.join("src/models/voice-preview.js"),
            include_str!("../../src/models/voice-preview.js"),
        ).unwrap();
        fs::write(
            root.join("src/safe-child-env.js"),
            include_str!("../../src/safe-child-env.js"),
        ).unwrap();
        fs::write(root.join("package.json"), r#"{"type":"module"}"#).unwrap();
        fs::write(setup.join("studio-discord.mjs"), concat!(r#"
          globalThis.fetch = async (url, opts) => {
            if (opts.headers.Authorization !== 'Bot test.fixture.local' || process.argv.length !== 2) throw Error();
            const me = {id:'10000000000000001',bot:true};
            return {status:200,json:async () => url.endsWith('/@me') ? me : [me]};
          };
        "#, include_str!("../../setup/studio-discord.mjs"))).unwrap();
        fs::write(setup.join("start.ps1"),r#"
          if ($env:KIKU_STUDIO_SESSION -notmatch '^[a-f0-9]{32}$' -or !$env:KIKU_STUDIO_PARENT) { exit 1 }
          Write-Output 'ignored log line'
          Write-Output 'KIKU_STUDIO_STATUS=login'
          Write-Output 'KIKU_STUDIO_STATUS=ready'
        "#).unwrap();
        let mut bot = Bot {
            root: Some(root.clone()),
            ..Bot::default()
        };
        bot.run(Action::Inspect);
        finish(&mut bot);
        assert!(bot.dialog && !bot.has_token && !root.join(".env").exists());
        bot.token = TextEdit::new("test.fixture.local").secure();
        bot.run(Action::Save);
        finish(&mut bot);
        assert!(bot.has_token && bot.token.text.is_empty() && bot.guild == "10000000000000001");
        check_launch(&mut bot);
        let response = configure(&root, Zeroizing::new(br#"{"action":"api-keys"}"#.to_vec())).unwrap();
        assert_eq!(response["providers"]["api-fish"]["saved"], false);
        assert!(!response.to_string().contains("test.fixture.local"));
        let mut next = Bot {
            root: Some(root.clone()),
            ..Bot::default()
        };
        next.run(Action::Inspect);
        finish(&mut next);
        check_launch(&mut next);
        let mut manual = Bot {
            root: Some(root.clone()),
            ..Bot::default()
        };
        manual.run(Action::Auto);
        finish(&mut manual);
        manual.run(Action::Inspect);
        finish(&mut manual);
        assert!(!manual.auto_start && manual.has_token && manual.launch.is_none());
        fs::remove_dir_all(root).unwrap();
    }
}
