//! Discord voice rules. Edits stay local to the selected server until Save.
use super::*;
use serde_json::{Value, json};

mod permission_refresh;
mod permissions;
pub(super) use permission_refresh::poll as poll_permissions;

const API: &str = "/api/moderation";
const VOICE: [(&str, &str); 4] = [
    ("move", "Move to channel"),
    ("disconnect", "Disconnect"),
    ("mute", "Server mute"),
    ("deafen", "Server deafen"),
];
const SERIOUS: [(&str, &str); 4] = [
    ("warn", "Warn in voice chat"),
    ("timeout", "Timeout"),
    ("kick", "Kick from server"),
    ("ban", "Ban from server"),
];
const WARNING: &str = "Bitte bleib respektvoll. Verwarnpunkte: {points}.";
// Rune's shared switches and keyboard listboxes use static keys.
macro_rules! step_keys {
    ($n:literal) => {
        [
            concat!("step-", $n, "-enabled"),
            concat!("step-", $n, "-action"),
            concat!("step-", $n, "-channel"),
        ]
    };
}
const STEP_KEYS: [[&str; 3]; 8] = [
    step_keys!(0),
    step_keys!(1),
    step_keys!(2),
    step_keys!(3),
    step_keys!(4),
    step_keys!(5),
    step_keys!(6),
    step_keys!(7),
];
const MIN_BONDS: [(&str, &str); 4] = [
    ("anyone", "Anyone"),
    ("acquaintance", "Acquaintances (10+)"),
    ("friend", "Friends (30+)"),
    ("close", "Close friends (60+)"),
];

pub(super) static SHIELD: Icon = Icon {
    name: "voice-moderation",
    view: 16.0,
    body: r#"<path d="M8 1.5 14 4v3c0 3.8-2.9 6.3-6 7.5C4.9 13.3 2 10.8 2 7V4l6-2.5ZM5.4 7.7l1.8 1.8 3.5-3.6" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

#[derive(Default)]
pub(super) struct Moderation {
    servers: Vec<Server>,
    selected: usize,
    notice: String,
    pending: Option<Confirmation>,
    popup: Option<permissions::Popup>,
    check: Option<permission_refresh::Check>,
    points_notice: String,
}

enum Confirmation {
    Save(Value),
    Reset(String),
}

struct Total {
    key: String,
    name: String,
    points: u64,
}

struct Server {
    id: String,
    name: String,
    channels: Vec<(String, String)>,
    permissions: Value,
    bonds: Vec<Bond>,
    totals: Vec<Total>,
    last_result: String,
    draft: Draft,
}

// Refresh member summaries independently of the local rules draft.
struct Bond {
    name: String,
    level: &'static str,
    score: f32,
    history: String,
    banter: bool,
}

fn member_name(value: &Value) -> String {
    let name = value["name"].as_str().unwrap_or_default().trim();
    let has_id = name
        .split(|c: char| !c.is_ascii_digit())
        .any(|part| part.len() >= 17);
    if name.is_empty() || has_id {
        "Member"
    } else {
        name
    }
    .to_owned()
}

impl Bond {
    fn parse(value: &Value) -> Self {
        let sessions = value["sessions"].as_u64().unwrap_or_default();
        let seconds = value["seconds"].as_u64().unwrap_or_default();
        let time = match seconds {
            0..60 => format!("{seconds}s"),
            60..3600 => format!("{}m", seconds / 60),
            _ => format!("{}h {}m", seconds / 3600, seconds / 60 % 60),
        };
        let unit = if sessions == 1 { "session" } else { "sessions" };
        Self {
            name: member_name(value),
            level: match value["level"].as_str() {
                Some("close friend") => "Close friend",
                Some("friend") => "Friend",
                Some("acquaintance") => "Acquaintance",
                _ => "Stranger",
            },
            score: value["score"]
                .as_f64()
                .unwrap_or_default()
                .clamp(0.0, 100.0) as f32,
            history: format!("{sessions} {unit} · {time}"),
            banter: value["banter"].as_bool().unwrap_or(true),
        }
    }
}

struct Draft {
    rules: [Rule; 2],
    funny_min_bond: String,
    preview: bool,
    cooldown: u64,
    warning: TextEdit,
    timeout: TextEdit,
    reset_minutes: TextEdit,
    reset_after_last: bool,
    steps: Vec<Step>,
    dirty: bool,
}

struct Step {
    enabled: bool,
    points: TextEdit,
    action: String,
    channel: String,
    timeout: TextEdit,
}

fn number_input(value: &Value, fallback: u64) -> TextEdit {
    TextEdit::new(value.as_u64().unwrap_or(fallback).to_string())
}

fn number(input: &TextEdit, label: &str, min: u64, max: u64) -> Result<u64, String> {
    input
        .text
        .trim()
        .parse::<u64>()
        .ok()
        .filter(|n| (min..=max).contains(n))
        .ok_or_else(|| format!("{label} must be a whole number from {min} to {max}."))
}

impl Step {
    fn parse(value: &Value) -> Self {
        Self {
            enabled: value["enabled"].as_bool().unwrap_or(true),
            points: number_input(&value["points"], 1),
            action: value["action"].as_str().unwrap_or("warn").into(),
            channel: value["channelId"].as_str().unwrap_or_default().into(),
            timeout: number_input(&value["timeoutMinutes"], 5),
        }
    }
}

impl Draft {
    fn add_step(&mut self) {
        if self.steps.len() >= STEP_KEYS.len() {
            return;
        }
        let taken: Vec<_> = self
            .steps
            .iter()
            .filter_map(|s| number(&s.points, "Points", 1, 1000).ok())
            .collect();
        let next = taken.iter().max().copied().unwrap_or_default() + 1;
        let points = (next..=1000)
            .chain(1..next)
            .find(|n| !taken.contains(n))
            .unwrap();
        self.steps.push(Step::parse(&json!({"points":points})));
    }

    fn uses(&self, action: &str) -> bool {
        self.rules[1].action == action
            || (self.rules[1].action == "points"
                && self.steps.iter().any(|s| s.enabled && s.action == action))
    }

    fn destructive(&self) -> Option<&'static str> {
        if self.preview || !self.rules[1].enabled {
            return None;
        }
        match (self.uses("kick"), self.uses("ban")) {
            (true, true) => Some("kick or ban"),
            (true, false) => Some("kick"),
            (false, true) => Some("ban"),
            _ => None,
        }
    }
}

struct Rule {
    enabled: bool,
    action: String,
    channel: String,
    phrases: TextEdit,
}

impl Rule {
    fn parse(rule: &Value, default_action: &str) -> Self {
        let phrases = rule["phrases"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        let action = rule["action"].as_str().filter(|s| *s != "off");
        Self {
            enabled: action.is_some() && rule["enabled"].as_bool().unwrap_or(true),
            action: action.unwrap_or(default_action).into(),
            channel: rule["channelId"].as_str().unwrap_or_default().into(),
            phrases: TextEdit::new(phrases),
        }
    }

    fn payload(&self) -> Value {
        let phrases: Vec<_> = self
            .phrases
            .text
            .split([',', '\n'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        json!({
            "enabled": self.enabled,
            "action": self.action,
            "phrases": phrases,
            "channelId": if self.action == "move" { self.channel.as_str() } else { "" },
        })
    }
}

impl Server {
    fn voice_channels(row: &Value) -> Vec<(String, String)> {
        row["voiceChannels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| Some((c["id"].as_str()?.into(), c["name"].as_str()?.into())))
            .collect()
    }

    fn payload(&self) -> Result<Value, String> {
        let d = &self.draft;
        let active = d.rules[1].enabled && d.rules[1].action == "points";
        let missing = |id: &str| !self.channels.iter().any(|(key, _)| key == id);
        if d.rules
            .iter()
            .any(|r| r.enabled && r.action == "move" && missing(&r.channel))
            || (active
                && d.steps
                    .iter()
                    .any(|s| s.enabled && s.action == "move" && missing(&s.channel)))
        {
            return Err("Choose a destination for each active move action.".into());
        }
        let mut serious = d.rules[1].payload();
        let mut levels = Vec::new();
        let mut used = std::collections::HashSet::new();
        let timeout = |action: &str, input: &TextEdit| {
            let minutes = number(input, "Timeout in minutes", 1, 40320);
            if action == "timeout" {
                minutes
            } else {
                Ok(minutes.unwrap_or(5))
            }
        };
        for step in &d.steps {
            let points = number(&step.points, "Points", 1, 1000)?;
            if !used.insert(points) {
                return Err("Each step needs a different point threshold.".into());
            }
            levels.push(
                json!({"enabled":step.enabled,"points":points,"action":step.action,
                "channelId": if step.action=="move" {step.channel.as_str()} else {""},
                "timeoutMinutes":timeout(&step.action, &step.timeout)?}),
            );
        }
        let warning = d.warning.text.trim();
        if !(1..=300).contains(&warning.chars().count()) {
            return Err("Enter a warning of 1–300 characters.".into());
        }
        serious["steps"] = levels.into();
        serious["warning"] = warning.into();
        serious["timeoutMinutes"] = timeout(&d.rules[1].action, &d.timeout)?.into();
        serious["resetMinutes"] = number(&d.reset_minutes, "Reset in minutes", 0, 525600)?.into();
        serious["resetAfterLast"] = d.reset_after_last.into();
        Ok(json!({"guildId": self.id, "settings": {
            "previewOnly": self.draft.preview,
            "cooldownSeconds": self.draft.cooldown,
            "funnyMinBond": self.draft.funny_min_bond,
            "funny": self.draft.rules[0].payload(),
            "serious": serious,
        }}))
    }
}

impl Moderation {
    fn current(&self) -> Option<&Server> {
        self.servers.get(self.selected)
    }

    fn edit(&mut self) -> &mut Draft {
        self.notice.clear();
        self.pending = None;
        self.popup = None;
        let draft = &mut self.servers[self.selected].draft;
        draft.dirty = true;
        draft
    }

    // Both GET and POST return the server list, which can change order. Never
    // attach a draft to a different server or overwrite another server's edits.
    fn update(&mut self, data: &Value, saved: Option<&str>) {
        self.check = None;
        self.pending = None;
        self.popup = None;
        self.points_notice.clear();
        let selected = self.current().map(|server| server.id.clone());
        let mut drafts: HashMap<_, _> = self
            .servers
            .drain(..)
            .filter(|server| server.draft.dirty && Some(server.id.as_str()) != saved)
            .map(|server| (server.id, server.draft))
            .collect();
        self.servers = data["servers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| {
                let id = s["id"].as_str()?;
                let settings = &s["settings"];
                let serious = &settings["serious"];
                Some(Server {
                    id: id.into(),
                    name: s["name"].as_str()?.into(),
                    permissions: s["permissions"].clone(),
                    channels: Server::voice_channels(s),
                    bonds: s["bonds"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .take(50)
                        .map(Bond::parse)
                        .collect(),
                    totals: s["points"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|p| {
                            Some(Total {
                                key: p["key"].as_str()?.into(),
                                name: member_name(p),
                                points: p["points"].as_u64()?,
                            })
                        })
                        .collect(),
                    last_result: s["lastResult"].as_str().unwrap_or_default().into(),
                    draft: drafts.remove(id).unwrap_or_else(|| Draft {
                        rules: [
                            Rule::parse(&settings["funny"], "disconnect"),
                            Rule::parse(serious, "points"),
                        ],
                        steps: match serious["steps"].as_array().filter(|a| !a.is_empty()) {
                            Some(rows) => {
                                rows.iter().take(STEP_KEYS.len()).map(Step::parse).collect()
                            }
                            None => vec![
                                Step::parse(&json!({"points":1,"action":"warn"})),
                                Step::parse(&json!({"points":2,"action":"timeout"})),
                            ],
                        },
                        warning: TextEdit::new(serious["warning"].as_str().unwrap_or(WARNING)),
                        timeout: number_input(&serious["timeoutMinutes"], 5),
                        reset_minutes: number_input(&serious["resetMinutes"], 1440),
                        reset_after_last: serious["resetAfterLast"].as_bool().unwrap_or(true),
                        funny_min_bond: settings["funnyMinBond"]
                            .as_str()
                            .filter(|value| MIN_BONDS.iter().any(|(id, _)| id == value))
                            .unwrap_or("friend")
                            .into(),
                        preview: settings["previewOnly"].as_bool().unwrap_or(true),
                        cooldown: settings["cooldownSeconds"].as_u64().unwrap_or(60),
                        dirty: false,
                    }),
                })
            })
            .collect();
        self.selected = self
            .servers
            .iter()
            .position(|g| Some(&g.id) == selected.as_ref())
            .unwrap_or_default();
        self.notice = if saved.is_some() {
            "Rules saved for this server.".into()
        } else {
            String::new()
        };
    }
}

pub(super) fn refresh(st: &mut State) {
    st.moderation.pending = None;
    st.moderation.popup = None;
    if st.brain_ui.dev {
        return;
    }
    match bridge::get_private(API) {
        Ok(data) => {
            st.moderation.update(&data, None);
            permission_refresh::request(st);
        }
        Err(error) => {
            st.moderation.check = None;
            for server in &mut st.moderation.servers {
                server.permissions = Value::Null;
            }
            st.moderation.notice = format!("Could not refresh rules. {error}");
        }
    }
}

// Returning from Safety follows its server silently. Only picking a server
// in the Rules dropdown should open a new permission dialog.
pub(super) fn sync_server(st: &mut State, id: &str) {
    let panel = &mut st.moderation;
    let Some(index) = panel.servers.iter().position(|server| server.id == id) else {
        return;
    };
    panel.selected = index;
    panel.pending = None;
    panel.popup = None;
    panel.points_notice.clear();
    panel.notice.clear();
    permission_refresh::request(st);
}

impl Moderation {
    // A previous confirmation must never authorize a different server or draft.
    fn save_request(&mut self, confirmed: bool) -> Result<Option<Value>, String> {
        let pending = self.pending.take();
        let Some(server) = self.current() else {
            return Ok(None);
        };
        let mut body = server.payload()?;
        if server.draft.destructive().is_some() {
            if !confirmed
                || !matches!(pending,Some(Confirmation::Save(previous)) if previous == body)
            {
                self.pending = Some(Confirmation::Save(body));
                return Ok(None);
            }
            body["confirmDestructive"] = true.into();
        } else if confirmed {
            return Ok(None);
        }
        Ok(Some(body))
    }
}

fn save(st: &mut State, confirmed: bool) {
    if !confirmed && permissions::review_save(&mut st.moderation) {
        return;
    }
    save_after_review(st, confirmed);
}

fn save_after_review(st: &mut State, confirmed: bool) {
    let panel = &mut st.moderation;
    let request = panel.save_request(confirmed).and_then(|body| {
        let Some(body) = body else { return Ok(None) };
        if st.brain_ui.dev {
            return Err("Demo only. No changes were saved.".into());
        }
        bridge::post(API, &body)
            .map(Some)
            .map_err(|e| format!("Rules not saved. {e}"))
    });
    match request {
        Ok(Some(data)) => {
            let id = panel.current().map(|g| g.id.clone());
            panel.update(&data, id.as_deref());
        }
        Ok(None) => panel.notice.clear(),
        Err(message) => panel.notice = message,
    }
}

fn reset_points(st: &mut State) {
    let panel = &mut st.moderation;
    let Some(Confirmation::Reset(key)) = panel.pending.take() else {
        return;
    };
    let Some(server) = panel.current() else {
        return;
    };
    if !server.totals.iter().any(|total| total.key == key) {
        return;
    }
    if st.brain_ui.dev {
        panel.points_notice = "Demo only. No points were reset.".into();
        return;
    }
    match bridge::post(API, &json!({"guildId":server.id,"resetPoints":key})) {
        Ok(data) => {
            panel.update(&data, None);
            panel.points_notice = "Points reset for this speaker.".into();
        }
        Err(e) => panel.points_notice = format!("Could not reset points. {e}"),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Funny,
    Serious,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Choice {
    Server,
    Cooldown,
    MinBond,
    Action(Kind),
    Channel(Kind),
    StepAction(usize),
    StepChannel(usize),
}

impl Choice {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Server => "moderation-server",
            Self::Cooldown => "moderation-cooldown",
            Self::MinBond => "funny-min-bond",
            Self::Action(Kind::Funny) => "funny-action",
            Self::Action(Kind::Serious) => "serious-action",
            Self::Channel(Kind::Funny) => "funny-channel",
            Self::Channel(Kind::Serious) => "serious-channel",
            Self::StepAction(i) => STEP_KEYS[i][1],
            Self::StepChannel(i) => STEP_KEYS[i][2],
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Server => "Discord server",
            Self::Cooldown => "Cooldown per speaker",
            Self::MinBond => "Who can trigger Funny",
            Self::Action(Kind::Funny) => "Funny action",
            Self::Action(Kind::Serious) => "Serious action",
            Self::Channel(_) | Self::StepChannel(_) => "Destination channel",
            Self::StepAction(_) => "Action",
        }
    }

    pub(super) fn items(self, s: &State) -> Vec<(String, String)> {
        let Some(server) = s.moderation.current() else {
            return Vec::new();
        };
        match self {
            Self::Server => s
                .moderation
                .servers
                .iter()
                .map(|g| (g.id.clone(), g.name.clone()))
                .collect(),
            Self::Cooldown => [0, 10, 30, 60, 120, 300]
                .map(|n| {
                    (
                        n.to_string(),
                        if n == 0 {
                            "Off".into()
                        } else {
                            format!("{n} seconds")
                        },
                    )
                })
                .into(),
            Self::MinBond => MIN_BONDS.map(|(id, name)| (id.into(), name.into())).into(),
            Self::Action(Kind::Funny) => VOICE.map(|(id, name)| (id.into(), name.into())).into(),
            Self::StepAction(i) if i >= server.draft.steps.len() => Vec::new(),
            Self::Action(Kind::Serious) | Self::StepAction(_) => {
                let points = matches!(self, Self::Action(_)).then_some(("points", "Points"));
                points
                    .into_iter()
                    .chain(SERIOUS)
                    .chain(VOICE)
                    .map(|(id, label)| (id.into(), label.into()))
                    .collect()
            }
            Self::Channel(kind) if server.draft.rules[kind as usize].action == "move" => {
                server.channels.clone()
            }
            Self::StepChannel(i)
                if server
                    .draft
                    .steps
                    .get(i)
                    .is_some_and(|step| step.action == "move") =>
            {
                server.channels.clone()
            }
            Self::Channel(_) | Self::StepChannel(_) => Vec::new(),
        }
    }

    pub(super) fn selection(self, s: &State) -> String {
        let Some(server) = s.moderation.current() else {
            return String::new();
        };
        match self {
            Self::Server => server.id.clone(),
            Self::Cooldown => server.draft.cooldown.to_string(),
            Self::MinBond => server.draft.funny_min_bond.clone(),
            Self::Action(kind) => server.draft.rules[kind as usize].action.clone(),
            Self::StepAction(i) => server.draft.steps[i].action.clone(),
            Self::Channel(_) | Self::StepChannel(_) => {
                let id = match self {
                    Self::Channel(kind) => &server.draft.rules[kind as usize].channel,
                    Self::StepChannel(i) => &server.draft.steps[i].channel,
                    _ => unreachable!(),
                };
                if server.channels.is_empty() {
                    "No voice channels".into()
                } else if server.channels.iter().any(|(key, _)| key == id) {
                    id.clone()
                } else {
                    "Choose a voice channel".into()
                }
            }
        }
    }

    pub(super) fn choose(self, st: &mut State, id: &str) {
        if !self.items(st).iter().any(|(key, _)| key == id) {
            return;
        }
        let panel = &mut st.moderation;
        match self {
            Self::Server => {
                sync_server(st, id);
                permissions::show_for_server(st, self.key());
                return;
            }
            Self::Cooldown => {
                if let Ok(n) = id.parse() {
                    panel.edit().cooldown = n;
                }
            }
            Self::MinBond => panel.edit().funny_min_bond = id.into(),
            Self::Action(kind) => panel.edit().rules[kind as usize].action = id.into(),
            Self::Channel(kind) => panel.edit().rules[kind as usize].channel = id.into(),
            Self::StepAction(i) => panel.edit().steps[i].action = id.into(),
            Self::StepChannel(i) => panel.edit().steps[i].channel = id.into(),
        }
        if matches!(
            self,
            Self::Action(_) | Self::Channel(_) | Self::StepAction(_) | Self::StepChannel(_)
        ) {
            permissions::review(panel, self.key(), Some(self));
        }
    }

    fn select(self, s: &State) -> El {
        dropdown::select(s, Field::Moderation(self))
    }
}

fn hint(message: impl Into<String>) -> El {
    text(message.into())
        .font(type_::LABEL)
        .color(muted())
        .w_full()
        .max_lines(6)
}

fn button(s: &State, key: &str, label: &'static str, press: impl Fn(&mut State) + 'static) -> El {
    controls::button(
        s,
        key,
        row()
            .h(34.0)
            .px(12.0)
            .radius(8.0)
            .center()
            .role("button")
            .label(label)
            .focusable(true)
            .on_press(press)
            .child(text(label).font(type_::LABEL).color(ink())),
    )
}

fn field(
    edit: &TextEdit,
    key: &str,
    label: &'static str,
    multiline: bool,
    lens: impl Fn(&mut Draft) -> &mut TextEdit + 'static,
) -> El {
    let input = text_input(edit, type_::BODY)
        .key(key)
        .label(label)
        .color(ink())
        .w_full()
        .on_edit(move |st: &mut State| lens(st.moderation.edit()));
    let frame = el()
        .w_full()
        .px(10.0)
        .radius(9.0)
        .fill(panel())
        .border(1.0, line());
    if multiline {
        frame.py(10.0).min_h(40.0).child(input)
    } else {
        frame.h(42.0).center_y().child(input.single_line())
    }
}

fn number_field(
    edit: &TextEdit,
    key: &str,
    label: &'static str,
    lens: impl Fn(&mut Draft) -> &mut TextEdit + 'static,
) -> El {
    col()
        .gap(8.0)
        .child(text(label).font(type_::LABEL).color(muted()))
        .child(field(edit, key, label, false, lens))
}

fn toggle(
    s: &State,
    key: &'static str,
    label: &'static str,
    on: bool,
    press: impl Fn(&mut State) + 'static,
) -> El {
    row()
        .center_y()
        .gap(8.0)
        .child(
            text(if on { "On" } else { "Off" })
                .font(type_::LABEL)
                .color(if on { ink() } else { muted() })
                .w(24.0),
        )
        .child(switch(s, key, on, label, press))
}

fn warning(draft: &Draft) -> El {
    col()
        .w_full()
        .gap(6.0)
        .child(hint(
            "Warning · Kiku pings the speaker in voice chat. Use {points} for their total.",
        ))
        .child(field(
            &draft.warning,
            "serious-warning",
            "Warning message",
            true,
            |d| &mut d.warning,
        ))
}

fn rule_card(s: &State, draft: &Draft, kind: Kind) -> El {
    let (title, key, label, enable_key, switch_label, description) = match kind {
        Kind::Funny => (
            "FUNNY",
            "funny-phrases",
            "Funny phrases",
            "funny-enabled",
            "Enable Funny",
            "The entire utterance must match. Up to 12 phrases.",
        ),
        Kind::Serious => (
            "SERIOUS",
            "serious-phrases",
            "Serious phrases",
            "serious-enabled",
            "Enable Serious",
            "Matches whole words anywhere. Up to 50 phrases. Takes priority.",
        ),
    };
    let rule = &draft.rules[kind as usize];
    let mut actions = row()
        .w_full()
        .gap(12.0)
        .flex_wrap()
        .child(Choice::Action(kind).select(s));
    if kind == Kind::Funny {
        actions = actions.child(Choice::MinBond.select(s));
    } else if rule.action == "timeout" {
        actions = actions.child(
            number_field(&draft.timeout, "serious-timeout", "Timeout (min)", |d| {
                &mut d.timeout
            })
            .min_w(135.0)
            .grow(1.0),
        );
    }
    let mut body = card_frame(s, title)
        .gap(10.0)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text(title)
                        .font(rune::TextStyle::new(11.0, 640.0))
                        .color(muted()),
                )
                .child(el().grow(1.0))
                .child(toggle(
                    s,
                    enable_key,
                    switch_label,
                    rule.enabled,
                    move |st| {
                        let r = &mut st.moderation.edit().rules[kind as usize];
                        r.enabled = !r.enabled;
                        if r.enabled {
                            permissions::review(
                                &mut st.moderation,
                                enable_key,
                                Some(Choice::Action(kind)),
                            );
                        }
                    },
                )),
        )
        .child(hint(description))
        .child(field(&rule.phrases, key, label, true, move |d| {
            &mut d.rules[kind as usize].phrases
        }))
        .child(actions);
    if rule.action == "move" {
        body = body.child(
            row()
                .key(format!("{key}-destination"))
                .w_full()
                .child(Choice::Channel(kind).select(s)),
        );
    }
    if kind == Kind::Serious {
        if rule.action == "warn"
            || (rule.action == "points" && draft.steps.iter().any(|step| step.action == "warn"))
        {
            body = body.child(warning(draft).key("moderation-warning-template"));
        }
        body = body.child(hint(
            "Serious applies at every friendship level, even when banter is off.",
        ));
    }
    col().min_w(258.0).grow(1.0).child(body)
}

fn step_row(s: &State, d: &Draft, i: usize) -> El {
    let step = &d.steps[i];
    let mut line = row()
        .w_full()
        .center_y()
        .flex_wrap()
        .gap(12.0)
        .child(
            row()
                .center_y()
                .gap(12.0)
                .child(toggle(
                    s,
                    STEP_KEYS[i][0],
                    "Enable step",
                    step.enabled,
                    move |st| {
                        let step = &mut st.moderation.edit().steps[i];
                        step.enabled = !step.enabled;
                        if step.enabled {
                            permissions::review(
                                &mut st.moderation,
                                STEP_KEYS[i][0],
                                Some(Choice::StepAction(i)),
                            );
                        }
                    },
                ))
                .child(
                    number_field(
                        &step.points,
                        &format!("step-{i}-points"),
                        "Points",
                        move |d| &mut d.steps[i].points,
                    )
                    .w(94.0),
                ),
        )
        .child(Choice::StepAction(i).select(s));
    line = match step.action.as_str() {
        "move" => line.child(Choice::StepChannel(i).select(s)),
        "timeout" => line.child(
            number_field(
                &step.timeout,
                &format!("step-{i}-minutes"),
                "Timeout (min)",
                move |d| &mut d.steps[i].timeout,
            )
            .grow(1.0)
            .min_w(135.0),
        ),
        "warn" => line.child(
            col()
                .grow(1.0)
                .min_w(135.0)
                .child(hint("Uses the warning above.")),
        ),
        _ => line,
    };
    if d.steps.len() > 1 {
        line = line.child(
            button(s, &format!("remove-step-{i}"), "Remove", move |st| {
                let d = st.moderation.edit();
                if i < d.steps.len() && d.steps.len() > 1 {
                    d.steps.remove(i);
                }
            })
            .label(format!("Remove step {}", i + 1)),
        );
    }
    line
}

fn points_card(s: &State, d: &Draft) -> El {
    let mut body=col().w_full().gap(11.0)
        .child(hint("Each non-overlapping match adds one point, even in the same utterance. Only the highest step reached applies."))
        .child(hint("The cooldown limits repeats of the same step. Points still count and higher steps can trigger immediately."));
    for i in 0..d.steps.len() {
        body = body
            .child(el().w_full().h(1.0).fill(line()))
            .child(step_row(s, d, i));
    }
    let add = if d.steps.len() < STEP_KEYS.len() {
        button(s, "add-step", "Add step", |st| {
            let d = st.moderation.edit();
            d.add_step();
            let i = d.steps.len() - 1;
            permissions::review(&mut st.moderation, "add-step", Some(Choice::StepAction(i)));
        })
    } else {
        text("8 steps maximum").font(type_::LABEL).color(muted())
    };
    let reset = row()
        .w_full()
        .center_y()
        .flex_wrap()
        .gap(14.0)
        .child(add)
        .child(
            number_field(
                &d.reset_minutes,
                "points-reset-minutes",
                "Minutes since last match · 0 = never",
                |d| &mut d.reset_minutes,
            )
            .grow(1.0)
            .min_w(210.0),
        )
        .child(
            row()
                .gap(12.0)
                .center_y()
                .grow(1.0)
                .min_w(210.0)
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .child(hint("Reset after the highest enabled step")),
                )
                .child(toggle(
                    s,
                    "points-reset-after-last",
                    "Reset after the highest enabled step",
                    d.reset_after_last,
                    |st| {
                        let d = st.moderation.edit();
                        d.reset_after_last = !d.reset_after_last;
                    },
                )),
        );
    card(
        s,
        "SERIOUS · POINTS",
        body.child(el().w_full().h(1.0).fill(line())).child(reset),
    )
}

fn totals_card(s: &State, server: &Server) -> El {
    let mut body=col().w_full().gap(9.0).child(hint("Live totals for this server. A reset takes effect immediately, even when you are previewing rules."));
    if !s.moderation.points_notice.is_empty() {
        body = body.child(hint(&s.moderation.points_notice));
    }
    if server.totals.is_empty() {
        body = body.child(hint("No active points."));
    }
    for (i, total) in server.totals.iter().enumerate() {
        let key = total.key.clone();
        let pending =
            matches!(&s.moderation.pending,Some(Confirmation::Reset(active)) if active==&key);
        let mut item = row()
            .w_full()
            .flex_wrap()
            .center_y()
            .gap(12.0)
            .child(
                text(total.name.clone())
                    .font(type_::BODY)
                    .color(ink())
                    .grow(1.0)
                    .min_w(90.0)
                    .max_lines(1)
                    .truncate(),
            )
            .child(
                text(if total.points == 1 {
                    "1 point".into()
                } else {
                    format!("{} points", total.points)
                })
                .font(type_::LABEL)
                .color(muted()),
            );
        if pending {
            item = item
                .child(button(
                    s,
                    "points-reset-confirm",
                    "Confirm reset",
                    reset_points,
                ))
                .child(button(s, "points-reset-cancel", "Cancel", |st| {
                    st.moderation.pending = None
                }))
                .on_escape(|st: &mut State, _| st.moderation.pending = None);
        } else {
            item = item.child(
                button(s, &format!("points-reset-{i}"), "Reset points", move |st| {
                    st.moderation.points_notice.clear();
                    st.moderation.pending = Some(Confirmation::Reset(key.clone()));
                })
                .label(format!("Reset points for {}", total.name)),
            );
        }
        body = body.child(item);
    }
    card(s, "ACTIVE POINTS", body)
}

fn friendships(s: &State, members: &[Bond]) -> El {
    let mut body = col().w_full().gap(9.0).child(hint(
        "Scores, time and banter follow each Discord account across servers. Use /personality bond to manage them.",
    ));
    if members.is_empty() {
        body = body.child(hint("No recent speakers on this server yet."));
    }
    for (index, member) in members.iter().enumerate() {
        let mut identity = row().grow(1.0).min_w(172.0).center_y().gap(8.0).child(
            text(member.name.clone())
                .font(type_::BODY)
                .color(ink())
                .min_w(0.0)
                .grow(1.0)
                .max_lines(1)
                .truncate(),
        );
        if !member.banter {
            identity = identity.child(
                text("Banter off")
                    .key(format!("banter-off-{index}"))
                    .font(type_::LABEL)
                    .color(muted()),
            );
        }
        let usage = row()
            .min_w(214.0)
            .grow(1.0)
            .gap(12.0)
            .center_y()
            .flex_wrap()
            .child(identity)
            .child(
                text(member.history.clone())
                    .font(type_::LABEL)
                    .color(muted()),
            );
        let bar = row()
            .grow(1.0)
            .min_w(32.0)
            .h(5.0)
            .radius(3.0)
            .fill(line())
            .child(
                el().grow(member.score)
                    .h(5.0)
                    .radius(3.0)
                    .fill(s.tint.accent()),
            )
            .child(el().grow(100.0 - member.score));
        let rating = row()
            .min_w(214.0)
            .grow(1.0)
            .gap(10.0)
            .center_y()
            .child(text(member.level).font(type_::LABEL).color(ink()).w(92.0))
            .child(bar)
            .child(
                text(format!("{} / 100", member.score))
                    .font(type_::LABEL)
                    .color(muted())
                    .w(66.0),
            );
        body = body.child(el().w_full().h(1.0).fill(line())).child(
            row()
                .key(format!("bond-{index}"))
                .w_full()
                .gap(16.0)
                .center_y()
                .flex_wrap()
                .child(usage)
                .child(rating),
        );
    }
    card(s, "FRIENDSHIPS · PRIVATE", body)
}

pub(super) fn page(s: &State) -> El {
    let m = &s.moderation;
    let refresh_button = controls::button(
        s,
        "moderation-refresh",
        row()
            .h(34.0)
            .px(12.0)
            .radius(8.0)
            .center()
            .gap(6.0)
            .role("button")
            .label("Refresh rules")
            .focusable(true)
            .on_press(refresh)
            .child(icon(&controls::REFRESH, 14.0).color(ink()))
            .child(text("Refresh").font(type_::LABEL).color(ink())),
    );
    let Some(server) = m.current() else {
        return card(
            s,
            "VOICE MODERATION",
            col()
                .w_full()
                .gap(12.0)
                .child(hint(if m.notice.is_empty() {
                    "No servers available. Start the bot and refresh."
                } else {
                    &m.notice
                }))
                .child(refresh_button),
        );
    };
    let draft = &server.draft;
    let preview = row()
        .w_full()
        .center_y()
        .gap(12.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(text("Preview only").font(type_::BODY).color(ink()))
                .child(hint(if draft.preview {
                    "Preview uses separate points and leaves Discord unchanged. Refresh to see the last match."
                } else {
                    "Live actions affect only the speaker. Quotes and recognition errors can also match."
                })),
        )
        .child(toggle(
            s,
            "moderation-preview",
            "Preview only",
            draft.preview,
            |st| {
                let draft = st.moderation.edit();
                draft.preview = !draft.preview;
                if !draft.preview {
                    permissions::review(&mut st.moderation, "moderation-preview", None);
                }
            },
        ));
    let save_button = accent_button(
        s,
        row()
            .key("moderation-save")
            .h(34.0)
            .px(14.0)
            .radius(9.0)
            .center()
            .role("button")
            .focusable(true)
            .label("Save rules")
            .on_press_tx(|st: &mut State, tx| {
                save(st, false);
                if matches!(st.moderation.pending, Some(Confirmation::Save(_))) {
                    tx.scroll_into_view("confirm-live");
                    tx.focus("cancel-live", true);
                }
            })
            .child(text("Save rules").font(type_::LABEL).color(base())),
        false,
        "moderation-save",
    );
    let status = if !m.notice.is_empty() {
        &m.notice
    } else if draft.dirty {
        "Unsaved changes. The saved rules still apply."
    } else if server.last_result.is_empty() {
        "No matches yet"
    } else {
        &server.last_result
    };
    let mut settings = col()
        .w_full()
        .gap(12.0)
        .child(
            row()
                .w_full()
                .gap(14.0)
                .flex_wrap()
                .child(Choice::Server.select(s))
                .child(Choice::Cooldown.select(s)),
        )
        .child(preview)
        .child(
            row()
                .w_full()
                .gap(10.0)
                .center_y()
                .flex_wrap()
                .child(col().grow(1.0).min_w(158.0).child(hint(status)))
                .child(permissions::entry(s, server))
                .child(refresh_button)
                .child(save_button),
        );
    if matches!(m.pending, Some(Confirmation::Save(_)))
        && let Some(action) = draft.destructive()
    {
        let warning = format!(
            "Allow Kiku to {action} members automatically on {}? Quotes and speech recognition errors can trigger this. Saving these rules enables live actions.",
            server.name
        );
        let confirmation = col()
            .w_full()
            .gap(10.0)
            .padding(12.0)
            .fill(panel())
            .border(1.0, rim())
            .radius(9.0)
            .on_escape(|st: &mut State, _| st.moderation.pending = None)
            .child(hint(warning))
            .child(
                row()
                    .w_full()
                    .flex_wrap()
                    .gap(10.0)
                    .child(button(
                        s,
                        "confirm-live",
                        "Confirm and save live rules",
                        |st| save(st, true),
                    ))
                    .child(button(s, "cancel-live", "Cancel", |st| {
                        st.moderation.pending = None
                    })),
            );
        settings = settings.child(confirmation);
    }
    if s.duplex && !s.asr_sidecar {
        settings = settings.child(hint("Voice rules need transcription. For speech-to-speech, enable transcription in Settings → Voice."));
    }
    let mut page = col()
        .w_full()
        .gap(14.0)
        .child(card(s, "VOICE MODERATION", settings))
        .child(hint(
            "Separate phrases with commas or line breaks. Use 2–64 characters per phrase.",
        ))
        .child(
            row()
                .w_full()
                .flex_wrap()
                .gap(14.0)
                .child(rule_card(s, draft, Kind::Funny))
                .child(rule_card(s, draft, Kind::Serious)),
        );
    if draft.rules[1].action == "points" {
        page = page.child(points_card(s, draft).key("moderation-steps"));
    }
    if ["mute", "deafen"]
        .iter()
        .any(|a| draft.rules[0].action == *a || draft.uses(a))
    {
        page = page.child(
            hint("Server mute and deafen stay in effect until a moderator clears them in Discord.")
                .key("moderation-voice-note"),
        );
    }
    if draft.dirty {
        page = page.child(
            row()
                .key("moderation-unsaved")
                .w_full()
                .gap(10.0)
                .center_y()
                .flex_wrap()
                .child(col().grow(1.0).min_w(130.0).child(hint("Unsaved changes")))
                .child(controls::button(
                    s,
                    "moderation-review",
                    row()
                        .role("button")
                        .label("Review and save")
                        .focusable(true)
                        .h(34.0)
                        .px(12.0)
                        .radius(8.0)
                        .center()
                        .on_press_tx(|_: &mut State, tx| {
                            tx.scroll_into_view("moderation-save");
                            tx.focus("moderation-save", true);
                        })
                        .child(text("Review and save").font(type_::LABEL).color(ink())),
                )),
        );
    }
    page.child(totals_card(s, server))
        .child(friendships(s, &server.bonds))
}

pub(super) fn permissions_open(s: &State) -> bool {
    s.tab == Tab::Moderation
        && !s.integrations.safety
        && s.moderation.popup.is_some()
        && s.moderation.current().is_some()
}

pub(super) fn overlay(s: &State, root: El, width: f32, height: f32) -> El {
    if permissions_open(s) {
        permissions::overlay(s, root, width, height)
    } else {
        root
    }
}

pub(super) fn seed_permissions(st: &mut State) {
    seed(st);
    st.moderation.servers[0].permissions = permissions::fixture(true);
    permissions::open(st);
}

pub(super) fn seed(st: &mut State) {
    st.brain_ui.dev = true;
    st.tab = Tab::Moderation;
    st.integrations.safety = false;
    st.moderation.update(&json!({"servers":[{
        "id":"demo","name":"Demo server",
        "permissions":permissions::fixture(false),
        "points":[{"key":"sample","name":"Robin","points":1}],
        "voiceChannels":[{"id":"lounge","name":"Lounge"},{"id":"quiet","name":"Quiet room"}],
        "bonds":[
            {"name":"Mika","score":74.5,"level":"close friend","sessions":16,"seconds":15660,"banter":true},
            {"name":"Robin","score":36,"level":"friend","sessions":8,"seconds":6240,"banter":false},
            {"name":"Alex","score":14,"level":"acquaintance","sessions":3,"seconds":2400,"banter":true}
        ],
        "settings":{
            "previewOnly":true,"cooldownSeconds":60,"funnyMinBond":"friend",
            "funny":{"enabled":true,"action":"move","channelId":"quiet","phrases":["Kiku Abflug","Kiku eject me"]},
            "serious":{"enabled":true,"action":"points","channelId":"","phrases":["du Idiot","you idiot"]}
        }
    }]}), None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::Runtime;

    #[test]
    fn drafts_survive_refresh_and_server_reordering_but_never_cross_servers() {
        let mut s = State::default();
        let a = json!({"id":"a", "name":"A", "voiceChannels":[{"id":"lounge","name":"Lounge"}]});
        let b = json!({"id":"b", "name":"B", "voiceChannels":[]});
        let data = json!({"servers":[a, b]});
        s.moderation.update(&data, None);
        assert_eq!(Choice::MinBond.selection(&s), "friend");
        Choice::MinBond.choose(&mut s, "close");
        Choice::Action(Kind::Funny).choose(&mut s, "move");
        s.moderation.edit().rules[0].enabled = true;
        let channel = Choice::Channel(Kind::Funny);
        channel.choose(&mut s, "unknown");
        assert!(s.moderation.current().unwrap().payload().is_err());
        channel.choose(&mut s, "lounge");
        s.moderation.edit().rules[0].phrases = TextEdit::new(" Abflug, , eject me  ");
        Choice::Server.choose(&mut s, "b");
        Choice::Cooldown.choose(&mut s, "120");
        let body = s.moderation.current().unwrap().payload().unwrap();
        assert_eq!(body["guildId"], "b");
        assert_eq!(body["settings"]["previewOnly"], true);
        assert_eq!(body["settings"]["funnyMinBond"], "friend");
        assert_eq!(body["settings"]["cooldownSeconds"], 120);
        assert_eq!(body["settings"]["funny"]["action"], "disconnect");
        assert_eq!(body["settings"]["funny"]["enabled"], false);
        assert_eq!(body["settings"]["serious"]["enabled"], false);
        assert_eq!(body["settings"]["funny"]["channelId"], "");
        s.moderation.update(&json!({"servers":[b, a]}), Some("b"));
        assert_eq!(Choice::Server.selection(&s), "b");
        assert!(!s.moderation.current().unwrap().draft.dirty);
        Choice::Server.choose(&mut s, "a");
        let body = s.moderation.current().unwrap().payload().unwrap();
        assert_eq!(
            body["settings"]["funny"],
            json!({
                "enabled":true, "action":"move", "channelId":"lounge", "phrases":["Abflug", "eject me"]
            })
        );
        assert_eq!(body["settings"]["cooldownSeconds"], 60);
        assert_eq!(body["settings"]["funnyMinBond"], "close");
    }

    #[test]
    fn refresh_updates_private_scores_without_overwriting_or_uploading_drafts() {
        let mut s = State::default();
        let mut data = json!({"servers":[{
            "id":"a", "name":"A", "settings":{"funnyMinBond":"anyone"},
            "bonds":[{"name":"<@123456789012345678>","level":"stranger","score":0,"sessions":1,"seconds":42,"banter":false}]
        }]});
        s.moderation.update(&data, None);
        assert_eq!(Choice::MinBond.selection(&s), "anyone");
        let first = &s.moderation.current().unwrap().bonds[0];
        assert_eq!(first.name, "Member");
        assert_eq!(first.history, "1 session · 42s");
        assert!(!first.banter);
        Choice::MinBond.choose(&mut s, "acquaintance");
        Choice::MinBond.choose(&mut s, "invalid");
        data["servers"][0]["bonds"] = json!([{"name":"Alex","level":"friend","score":35.5,"sessions":8,"seconds":6180,"banter":true}]);
        s.moderation.update(&data, None);
        let server = s.moderation.current().unwrap();
        assert_eq!(server.bonds[0].name, "Alex");
        assert_eq!(server.bonds[0].score, 35.5);
        assert_eq!(server.bonds[0].history, "8 sessions · 1h 43m");
        let body = server.payload().unwrap();
        assert_eq!(body["settings"]["funnyMinBond"], "acquaintance");
        assert!(body.get("bonds").is_none() && body["settings"].get("bonds").is_none());
        assert!(body["settings"]["serious"].get("minBond").is_none());
    }

    fn click(rt: &mut Runtime<State>, key: &str, time: f64) {
        let [x, y, w, h] = rt
            .presented(key)
            .unwrap_or_else(|| panic!("missing {key}"))
            .0;
        rt.pointer_move(x + w * 0.5, y + h * 0.5);
        rt.pointer_down(x + w * 0.5, y + h * 0.5);
        rt.pointer_up(x + w * 0.5, y + h * 0.5);
        rt.frame(time);
        rt.frame(time + 0.3);
    }

    #[test]
    fn returning_to_moderation_keeps_the_draft_and_cancels_pending_confirmation() {
        let mut s = State::default();
        seed(&mut s);
        s.animations = false;
        s.moderation.edit().preview = false;
        s.moderation.edit().rules[1].action = "ban".into();
        let mut rt = Runtime::new(s, view, (1100.0, 900.0), rune::Env::new(true, 1.0));
        rt.frame(0.0);
        click(&mut rt, "moderation-save", 0.1);
        assert!(rt.presented("cancel-live").is_some());
        click(&mut rt, "Call", 0.6);
        assert!(rt.state.tab == Tab::Call);
        click(&mut rt, "history-back", 1.1);
        assert!(rt.state.tab == Tab::Moderation);
        assert!(rt.presented("cancel-live").is_none());
        let draft = &rt.state.moderation.current().unwrap().draft;
        assert!(draft.dirty && !draft.preview);
        assert_eq!(draft.rules[1].action, "ban");
        click(&mut rt, "serious-action", 1.6);
        assert!(rt.presented("serious-action-points").is_some());
    }

    #[test]
    fn friendship_filter_only_applies_to_funny_and_shows_opt_outs() {
        let mut s = State::default();
        seed(&mut s);
        s.animations = false;
        let mut rt = Runtime::new(s, view, (1380.0, 1650.0), rune::Env::new(true, 1.0));
        rt.frame(0.0);
        assert!(rt.presented("banter-off-1").is_some());
        assert!(rt.presented("banter-off-0").is_none());
        let [_, y, _, h] = rt.presented("bond-2").unwrap().0;
        assert!(y + h <= 1650.0);
        click(&mut rt, "funny-min-bond", 0.1);
        click(&mut rt, "funny-min-bond-close", 0.6);
        let body = rt.state.moderation.current().unwrap().payload().unwrap();
        assert_eq!(body["settings"]["funnyMinBond"], "close");
        assert_eq!(body["settings"]["serious"]["action"], "points");
    }

    #[test]
    fn rules_have_independent_actions_and_only_moves_show_a_destination() {
        let mut s = State::default();
        seed(&mut s);
        s.animations = false;
        let mut rt = Runtime::new(s, view, (1100.0, 900.0), rune::Env::new(true, 1.0));
        rt.frame(0.0);
        assert!(rt.presented("funny-channel").is_some());
        assert!(rt.presented("serious-channel").is_none());
        click(&mut rt, "serious-action", 0.1);
        click(&mut rt, "serious-action-move", 0.6);
        click(&mut rt, "serious-channel", 1.1);
        click(&mut rt, "serious-channel-lounge", 1.6);
        click(&mut rt, "moderation-preview", 2.1);
        let body = rt.state.moderation.current().unwrap().payload().unwrap();
        assert_eq!(body["settings"]["previewOnly"], false);
        assert_eq!(body["settings"]["serious"]["channelId"], "lounge");
        assert_eq!(body["settings"]["funny"]["channelId"], "quiet");
        click(&mut rt, "funny-enabled", 2.6);
        click(&mut rt, "serious-enabled", 3.1);
        let body = rt.state.moderation.current().unwrap().payload().unwrap();
        assert_eq!(body["settings"]["funny"]["enabled"], false);
        assert_eq!(body["settings"]["serious"]["enabled"], false);
        assert_eq!(body["settings"]["funny"]["channelId"], "quiet");
        assert_eq!(body["settings"]["serious"]["channelId"], "lounge");
        click(&mut rt, "moderation-save", 3.6);
        assert!(rt.state.moderation.notice.starts_with("Demo only"));
    }

    #[test]
    fn both_rules_and_the_save_button_are_reachable_in_narrow_windows() {
        for size in [(420.0, 480.0), (710.0, 550.0), (1100.0, 720.0)] {
            let mut s = State::default();
            seed(&mut s);
            s.animations = false;
            let mut rt = Runtime::new(s, view, size, rune::Env::new(true, 1.0));
            rt.frame(0.0);
            let mut time = 0.1;
            for key in [
                "moderation-server",
                "moderation-cooldown",
                "moderation-preview",
                "funny-enabled",
                "serious-enabled",
                "funny-phrases",
                "funny-action",
                "funny-min-bond",
                "funny-channel",
                "serious-phrases",
                "serious-action",
                "serious-warning",
                "step-0-enabled",
                "step-0-points",
                "step-0-action",
                "step-1-minutes",
                "remove-step-0",
                "add-step",
                "points-reset-minutes",
                "points-reset-after-last",
                "points-reset-0",
                "bond-0",
                "banter-off-1",
                "bond-2",
                "moderation-refresh",
                "moderation-permissions",
                "moderation-save",
            ] {
                rt.update(move |_, tx| tx.scroll_into_view(key));
                rt.frame(time);
                rt.frame(time + 0.3);
                time += 0.5;
                let [x, y, w, h] = rt
                    .presented(key)
                    .unwrap_or_else(|| panic!("missing {key}"))
                    .0;
                assert!(
                    x > 0.0 && y > 0.0 && w > 0.0 && h > 0.0 && x + w <= size.0 && y + h <= size.1,
                    "{key} at {x},{y} {w}×{h} on {size:?}"
                );
            }
            click(&mut rt, "moderation-save", time);
            assert!(rt.state.moderation.notice.starts_with("Demo only"));
        }
    }

    #[test]
    fn legacy_rules_get_toggles_and_a_default_escalation() {
        let mut s = State::default();
        s.moderation.update(
            &json!({"servers":[{"name":"Demo","id":"demo","settings":{
                "funny":{"action":"deafen","phrases":["quiet"]},
                "serious":{"action":"off","phrases":["go away"]}
            }}]}),
            None,
        );
        let body = s.moderation.current().unwrap().payload().unwrap();
        assert_eq!(body["settings"]["funny"]["enabled"], true);
        let serious = &body["settings"]["serious"];
        assert_eq!(serious["action"], "points");
        assert_eq!(serious["enabled"], false);
        assert_eq!(serious["steps"][0]["action"], "warn");
        assert_eq!(serious["steps"][1]["action"], "timeout");
        assert_eq!(serious["steps"][1]["timeoutMinutes"], 5);
        assert_eq!(serious["resetMinutes"], 1440);
        assert_eq!(serious["resetAfterLast"], true);
        assert_eq!(serious["warning"], WARNING);
        assert!(
            !Choice::Action(Kind::Funny)
                .items(&s)
                .iter()
                .any(|(id, _)| id == "ban" || id == "kick")
        );
        assert!(
            !Choice::StepAction(0)
                .items(&s)
                .iter()
                .any(|(id, _)| id == "points")
        );
    }

    #[test]
    fn thresholds_durations_and_expiry_are_validated_and_zero_cooldown_is_allowed() {
        let mut s = State::default();
        seed(&mut s);
        Choice::Cooldown.choose(&mut s, "0");
        let draft = s.moderation.edit();
        draft.steps[1].points = TextEdit::new("1");
        assert!(s.moderation.current().unwrap().payload().is_err());
        s.moderation.edit().steps[1].points = TextEdit::new("1001");
        assert!(s.moderation.current().unwrap().payload().is_err());
        s.moderation.edit().steps[1].points = TextEdit::new("1000");
        s.moderation.edit().steps[1].timeout = TextEdit::new("40321");
        assert!(s.moderation.current().unwrap().payload().is_err());
        s.moderation.edit().steps[1].timeout = TextEdit::new("40320");
        s.moderation.edit().reset_minutes = TextEdit::new("525601");
        assert!(s.moderation.current().unwrap().payload().is_err());
        let draft = s.moderation.edit();
        draft.reset_minutes = TextEdit::new("0");
        draft.warning = TextEdit::new("Please stop. {points}");
        draft.rules[1].phrases = TextEdit::new(
            (1..=50)
                .map(|i| format!("word {i}"))
                .collect::<Vec<_>>()
                .join("\n"),
        );
        for _ in 0..10 {
            draft.add_step();
        }
        let body = s.moderation.current().unwrap().payload().unwrap();
        assert_eq!(body["settings"]["cooldownSeconds"], 0);
        let serious = &body["settings"]["serious"];
        assert_eq!(serious["warning"], "Please stop. {points}");
        assert_eq!(serious["resetMinutes"], 0);
        assert_eq!(serious["steps"][1]["timeoutMinutes"], 40320);
        assert_eq!(serious["steps"].as_array().unwrap().len(), 8);
        assert_eq!(serious["phrases"].as_array().unwrap().len(), 50);
    }

    #[test]
    fn only_a_fresh_confirmation_can_authorize_destructive_live_rules() {
        let mut s = State::default();
        seed(&mut s);
        Choice::StepAction(1).choose(&mut s, "ban");
        let m = &mut s.moderation;
        assert!(
            m.save_request(false)
                .unwrap()
                .unwrap()
                .get("confirmDestructive")
                .is_none()
        );
        m.edit().preview = false;
        assert!(m.save_request(false).unwrap().is_none());
        m.edit().cooldown = 120;
        assert!(m.save_request(true).unwrap().is_none());
        assert_eq!(
            m.save_request(true).unwrap().unwrap()["confirmDestructive"],
            true
        );
        m.edit().steps[1].enabled = false;
        assert!(
            m.save_request(false)
                .unwrap()
                .unwrap()
                .get("confirmDestructive")
                .is_none()
        );
        m.edit().rules[1].action = "kick".into();
        assert!(m.save_request(false).unwrap().is_none());
        m.edit().rules[1].enabled = false;
        assert!(
            m.save_request(false)
                .unwrap()
                .unwrap()
                .get("confirmDestructive")
                .is_none()
        );
    }

    #[test]
    fn editor_adds_moves_disables_removes_and_confirms_a_speaker_reset() {
        let mut s = State::default();
        seed(&mut s);
        s.animations = false;
        let mut rt = Runtime::new(s, view, (1380., 1550.), rune::Env::new(true, 1.0));
        rt.frame(0.);
        let [_, y, _, h] = rt.presented("points-reset-minutes").unwrap().0;
        assert!(y + h < 1200.0, "step controls end at {}", y + h);
        for (i, key) in [
            "add-step",
            "step-2-action",
            "step-2-action-move",
            "step-2-channel",
            "step-2-channel-quiet",
            "step-1-enabled",
            "points-reset-after-last",
        ]
        .iter()
        .enumerate()
        {
            click(&mut rt, key, 0.1 + 0.5 * i as f64);
        }
        let body = rt.state.moderation.current().unwrap().payload().unwrap();
        let serious = &body["settings"]["serious"];
        assert_eq!(serious["steps"][2]["points"], 3);
        assert_eq!(serious["steps"][2]["channelId"], "quiet");
        assert_eq!(serious["steps"][1]["enabled"], false);
        assert_eq!(serious["resetAfterLast"], false);
        click(&mut rt, "remove-step-2", 4.0);
        assert_eq!(rt.state.moderation.current().unwrap().draft.steps.len(), 2);
        click(&mut rt, "points-reset-0", 4.5);
        click(&mut rt, "points-reset-cancel", 5.0);
        assert!(rt.state.moderation.pending.is_none());
        click(&mut rt, "points-reset-0", 5.5);
        click(&mut rt, "points-reset-confirm", 6.0);
        assert!(rt.state.moderation.points_notice.starts_with("Demo only"));
        assert!(rt.state.moderation.current().unwrap().draft.dirty);
    }

    #[test]
    fn cancelling_live_bans_leaves_the_draft_intact_and_does_not_confirm_later_saves() {
        let mut s = State::default();
        seed(&mut s);
        s.animations = false;
        Choice::Action(Kind::Serious).choose(&mut s, "ban");
        let mut rt = Runtime::new(s, view, (1100., 850.), rune::Env::new(true, 1.0));
        rt.frame(0.);
        click(&mut rt, "moderation-preview", 0.1);
        click(&mut rt, "moderation-save", 0.6);
        assert!(rt.presented("confirm-live").is_some());
        rt.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: Default::default(),
        });
        rt.frame(1.0);
        assert!(rt.state.moderation.pending.is_none());
        assert_eq!(Choice::Action(Kind::Serious).selection(&rt.state), "ban");
        click(&mut rt, "moderation-save", 1.3);
        click(&mut rt, "cancel-live", 1.8);
        assert!(rt.state.moderation.pending.is_none());
        click(&mut rt, "moderation-save", 2.3);
        click(&mut rt, "confirm-live", 2.8);
        assert!(rt.state.moderation.notice.starts_with("Demo only"));
        assert!(rt.state.moderation.pending.is_none());
    }
}
