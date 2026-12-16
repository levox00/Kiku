//! Discord integrations share one editor. The authenticated bridge supplies the
//! editable schema, display labels and current values, never client callbacks.
use super::*;
use serde_json::{Value, json};
use std::collections::HashSet;

mod profile;

pub(super) static SERVER_PROFILE: Icon = Icon {
    name: "server-profile",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"><rect x="2" y="4" width="20" height="16" rx="3"/><circle cx="9" cy="10" r="2.3"/><path d="M5 16q4-5.5 8 0M16 10h3M16 14h2"/></g>"#,
};

const API: &str = "/api/integrations";
const SERVER: &str = "integration-server";
const REFRESH: &str = "integration-refresh";
const SAVE: &str = "integration-save";

pub(super) static CHAT: Icon = Icon {
    name: "discord-chat",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M5 3h10q3 0 3 3v6q0 3-3 3H9l-5 4v-4q-2-.5-2-3V6q0-3 3-3Z"/><path d="M21 8v8q0 2-2 2v3l-4-3h-4M7 8h6M7 11h3"/></g>"#,
};
pub(super) static ACTIONS: Icon = Icon {
    name: "discord-actions",
    view: 24.0,
    body: r#"<path d="M14 2 4 14h7l-1 8 10-12h-7Z" stroke="currentColor" stroke-width="1.8" fill="none" stroke-linejoin="round"/>"#,
};
pub(super) static GAMING: Icon = Icon {
    name: "discord-games",
    view: 24.0,
    body: r#"<path d="M7 5h10q3 0 4 5l1 7q0 2-2 2t-5-4H9q-3 4-5 4t-2-2l1-7q1-5 4-5ZM6 10h4M8 8v4M15 11h.3M17.5 9h.3" stroke="currentColor" stroke-width="1.7" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub(super) static EVENTS: Icon = Icon {
    name: "discord-calendar",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="5" width="18" height="16" rx="3"/><path d="M3 10h18M8 3v4m8-4v4M9 15l2 2 4-4"/></g>"#,
};
pub(super) static SOUNDBOARD: Icon = Icon {
    name: "discord-soundboard",
    view: 24.0,
    body: r#"<path d="M3 10v4m4.5-8v12M12 3v18m4.5-14v10M21 9v6" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round"/>"#,
};
pub(super) static AUTONOMY: Icon = Icon {
    name: "autonomy-compass",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"><circle cx="12" cy="12" r="9.5"/><path d="M17 7 14 14 7 17 10 10Z"/></g>"#,
};
pub(super) static RELATIONSHIPS: Icon = Icon {
    name: "discord-relationships",
    view: 24.0,
    body: r#"<path d="M12 21 4 13C-2 6 6 0 12 6c6-6 14 0 8 7Z" stroke="currentColor" stroke-width="1.7" fill="none" stroke-linejoin="round"/>"#,
};
pub(super) static SAFETY: Icon = Icon {
    name: "discord-safety",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"><rect x="4" y="10" width="16" height="11" rx="3"/><path d="M7 10V8a5 5 0 0 1 10 0v2m-5 4v3"/></g>"#,
};

pub(super) fn page_id(tab: Tab) -> Option<&'static str> {
    Some(match tab {
        Tab::Chat => "chat",
        Tab::Actions => "actions",
        Tab::Gaming => "gaming",
        Tab::Events => "events",
        Tab::Soundboard => "soundboard",
        Tab::Relationships => "relationships",
        Tab::Autonomy => "autonomy",
        _ => return None,
    })
}

fn active(s: &State) -> Option<&'static str> {
    if s.tab == Tab::Personality && s.integrations.profile {
        Some("profile")
    } else if s.tab == Tab::Moderation && s.integrations.safety {
        Some("safety")
    } else {
        page_id(s.tab)
    }
}

#[derive(Default)]
pub(super) struct Integrations {
    pub(super) safety: bool,
    pub(super) profile: bool,
    profile_task: Option<profile::Task>,
    servers: Vec<Server>,
    selected: usize,
    notice: String,
    offline: bool,
}

struct Server {
    id: String,
    name: String,
    pages: HashMap<String, Page>,
}

struct Page {
    // Keep the most recent snapshot for an explicit reload after a conflict.
    latest: Value,
    form: Form,
}

struct Form {
    revision: String,
    sections: Vec<Section>,
}

struct Section {
    title: String,
    description: String,
    fields: Vec<Setting>,
}

struct Setting {
    key: String,
    label: String,
    help: String,
    original: Value,
    input: Input,
}

enum Input {
    Avatar(profile::Avatar),
    Toggle(bool),
    Select {
        id: String,
        options: Vec<(String, String)>,
    },
    Number {
        edit: TextEdit,
        min: i64,
        max: i64,
    },
    Text {
        edit: TextEdit,
        multiline: bool,
        limit: Option<u64>,
    },
}

impl Setting {
    fn parse(spec: &Value, settings: &Value) -> Option<Self> {
        let key = spec["key"].as_str()?.to_owned();
        let original = settings.get(&key)?.clone();
        let kind = spec["type"].as_str()?;
        let input = match kind {
            "avatar"
                if key == "avatar" && matches!(original.as_str(), Some("default" | "custom")) =>
            {
                Input::Avatar(profile::Avatar::Keep)
            }
            "toggle" => Input::Toggle(original.as_bool()?),
            "select" => Input::Select {
                id: original.as_str()?.into(),
                options: spec["options"]
                    .as_array()?
                    .iter()
                    .map(|o| Some((o["id"].as_str()?.into(), o["label"].as_str()?.into())))
                    .collect::<Option<_>>()?,
            },
            "number" => Input::Number {
                edit: TextEdit::new(original.as_i64()?.to_string()),
                min: spec["min"].as_i64().unwrap_or(i64::MIN),
                max: spec["max"].as_i64().unwrap_or(i64::MAX),
            },
            "text" | "multiline" => Input::Text {
                edit: TextEdit::new(original.as_str()?),
                multiline: kind == "multiline",
                limit: spec["maxLength"].as_u64(),
            },
            _ => return None,
        };
        Some(Self {
            key,
            label: spec["label"].as_str()?.into(),
            help: spec["help"].as_str().unwrap_or_default().into(),
            original,
            input,
        })
    }

    fn value(&self) -> Result<Value, String> {
        match &self.input {
            Input::Avatar(choice) => Ok(choice.value(&self.original)),
            Input::Toggle(on) => Ok((*on).into()),
            Input::Select { id, options } => {
                if options.iter().any(|(key, _)| key == id) || self.original == *id {
                    Ok(id.clone().into())
                } else {
                    Err(format!("Choose an available option for {}.", self.label))
                }
            }
            Input::Number { edit, min, max } => {
                let value = edit
                    .text
                    .trim()
                    .parse::<i64>()
                    .map_err(|_| format!("Enter a whole number for {}.", self.label))?;
                if value < *min || value > *max {
                    return Err(format!("{} must be between {min} and {max}.", self.label));
                }
                Ok(value.into())
            }
            Input::Text { edit, limit, .. } => {
                if let Some(max) = limit
                    && edit.text.chars().count() as u64 > *max
                {
                    return Err(format!("{} allows up to {max} characters.", self.label));
                }
                Ok(edit.text.clone().into())
            }
        }
    }
}

impl Form {
    fn parse(page: &Value) -> Option<Self> {
        let revision = page["revision"].as_str()?.to_owned();
        let mut sections = Vec::new();
        let mut keys = HashSet::new();
        for section in page["sections"].as_array()? {
            let mut fields = Vec::new();
            for spec in section["fields"].as_array()? {
                let setting = Setting::parse(spec, &page["settings"])?;
                if matches!(setting.input, Input::Avatar(_)) && page["id"] != "profile" {
                    return None;
                }
                if setting.key.is_empty() || !keys.insert(setting.key.clone()) {
                    return None;
                }
                fields.push(setting);
            }
            sections.push(Section {
                title: section["title"].as_str()?.into(),
                description: section["description"].as_str().unwrap_or_default().into(),
                fields,
            });
        }
        Some(Self { revision, sections })
    }

    fn fields(&self) -> impl Iterator<Item = &Setting> {
        self.sections.iter().flat_map(|section| &section.fields)
    }

    fn dirty(&self) -> bool {
        self.fields().any(|f| match &f.input {
            Input::Avatar(choice) => !matches!(choice, profile::Avatar::Keep),
            _ => f.value().as_ref() != Ok(&f.original),
        })
    }

    // Channel and role options can change without a settings revision.
    fn retain_inputs(&mut self, old: Self) {
        let mut inputs: HashMap<_, _> = old
            .sections
            .into_iter()
            .flat_map(|section| section.fields)
            .map(|field| (field.key, field.input))
            .collect();
        for field in self
            .sections
            .iter_mut()
            .flat_map(|section| &mut section.fields)
        {
            match (&mut field.input, inputs.remove(&field.key)) {
                (Input::Select { id, .. }, Some(Input::Select { id: previous, .. })) => {
                    *id = previous
                }
                (Input::Toggle(on), Some(Input::Toggle(previous))) => *on = previous,
                (Input::Avatar(choice), Some(Input::Avatar(previous))) => *choice = previous,
                (Input::Number { edit, .. }, Some(Input::Number { edit: previous, .. }))
                | (Input::Text { edit, .. }, Some(Input::Text { edit: previous, .. })) => {
                    *edit = previous
                }
                _ => {}
            }
        }
    }
}

impl Page {
    fn conflict(&self) -> bool {
        self.latest["revision"] != self.form.revision
    }

    fn request(&self, guild: &str, page: &str) -> Result<Value, String> {
        if self.conflict() {
            return Err(
                "Settings changed on the server. Review your draft before reloading.".into(),
            );
        }
        let mut settings = serde_json::Map::new();
        for field in self.form.fields() {
            settings.insert(field.key.clone(), field.value()?);
        }
        Ok(json!({"guildId":guild,"page":page,"settings":settings,"revision":self.form.revision}))
    }
}

impl Integrations {
    fn current(&self) -> Option<&Server> {
        self.servers.get(self.selected)
    }

    fn choose_server(&mut self, id: &str) {
        if let Some(index) = self.servers.iter().position(|g| g.id == id) {
            self.selected = index;
            if !self.offline {
                self.notice.clear();
            }
        }
    }

    // Saving a page acknowledges only that server and page. Navigating, opening
    // history and refreshing must leave every other draft intact.
    fn update(&mut self, data: &Value, saved: Option<(&str, &str)>) -> Result<(), String> {
        let invalid = "Could not read the integration settings. Update the bot and refresh.";
        if data["ok"] != true {
            return Err(invalid.into());
        }
        let mut servers = Vec::new();
        for source in data["servers"].as_array().ok_or(invalid)? {
            let mut pages = HashMap::new();
            for p in source["pages"].as_array().ok_or(invalid)? {
                let id = p["id"].as_str().ok_or(invalid)?;
                let recognized = matches!(id, "safety" | "profile")
                    || navigation::GROUPS
                        .iter()
                        .flat_map(|(_, tabs)| *tabs)
                        .any(|tab| page_id(*tab) == Some(id));
                if recognized && let Some(form) = Form::parse(p) {
                    pages.insert(
                        id.to_owned(),
                        Page {
                            latest: p.clone(),
                            form,
                        },
                    );
                }
            }
            servers.push(Server {
                id: source["id"].as_str().ok_or(invalid)?.into(),
                name: source["name"].as_str().ok_or(invalid)?.into(),
                pages,
            });
        }
        if let Some((guild, page)) = saved
            && !servers
                .iter()
                .any(|g| g.id == guild && g.pages.contains_key(page))
        {
            return Err(
                "The bot did not return this page. Refresh to check the saved settings.".into(),
            );
        }
        let selected = self.current().map(|s| s.id.clone());
        for previous in self.servers.drain(..) {
            let Some(server) = servers.iter_mut().find(|g| g.id == previous.id) else {
                continue;
            };
            for (id, page) in previous.pages {
                if saved == Some((server.id.as_str(), id.as_str())) || !page.form.dirty() {
                    continue;
                }
                if let Some(new) = server.pages.get_mut(&id) {
                    if new.form.revision == page.form.revision {
                        new.form.retain_inputs(page.form);
                    } else {
                        new.form = page.form;
                    }
                }
            }
        }
        self.servers = servers;
        self.selected = self
            .servers
            .iter()
            .position(|g| Some(&g.id) == selected.as_ref())
            .unwrap_or_default();
        self.offline = false;
        self.notice = if saved.is_some() {
            "Changes saved for this server.".into()
        } else {
            String::new()
        };
        Ok(())
    }
}

fn current(s: &State) -> Option<&Page> {
    s.integrations.current()?.pages.get(active(s)?)
}

fn edit(s: &mut State) -> &mut Form {
    let id = active(s).expect("an integration editor is active");
    let panel = &mut s.integrations;
    if !panel.offline {
        panel.notice.clear();
    }
    &mut panel.servers[panel.selected]
        .pages
        .get_mut(id)
        .expect("active editor")
        .form
}

pub(super) fn refresh(s: &mut State) {
    if s.brain_ui.dev {
        return;
    }
    let panel = &mut s.integrations;
    if let Err(message) = bridge::get_private(API)
        .map_err(|_| {
            "Could not load integrations. Check the bot connection and refresh.".to_string()
        })
        .and_then(|data| panel.update(&data, None))
    {
        panel.offline = true;
        panel.notice = message;
    }
}

fn save(s: &mut State) {
    let (Some(server), Some(id), Some(page)) = (s.integrations.current(), active(s), current(s))
    else {
        return;
    };
    if s.integrations.offline || !page.form.dirty() {
        return;
    }
    let guild = server.id.clone();
    let result = page
        .request(&guild, id)
        .and_then(|body| {
            if s.brain_ui.dev {
                return Err("Demo only. No changes were saved.".into());
            }
            bridge::post(API, &body).map_err(|err| format!("Changes not saved. {}", summary(&err)))
        })
        .and_then(|data| s.integrations.update(&data, Some((&guild, id))));
    if let Err(message) = result {
        s.integrations.notice = message;
    }
}

pub(super) fn show_moderation(s: &mut State, safety: bool) {
    let was_safety = s.integrations.safety;
    s.integrations.safety = safety;
    if safety {
        refresh(s);
        if !was_safety {
            let id = moderation::Choice::Server.selection(s);
            s.integrations.choose_server(&id);
        }
    } else {
        moderation::refresh(s);
        if was_safety && let Some(server) = s.integrations.current() {
            let id = server.id.clone();
            moderation::sync_server(s, &id);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Choice {
    Server,
    Setting(usize, usize),
}

impl Choice {
    fn setting(self, s: &State) -> Option<&Setting> {
        let Self::Setting(section, field) = self else {
            return None;
        };
        current(s)?.form.sections.get(section)?.fields.get(field)
    }

    pub(super) fn key(self, s: &State) -> String {
        match self.setting(s) {
            Some(setting) => format!("integration-{}-{}", active(s).unwrap(), setting.key),
            None => SERVER.into(),
        }
    }

    pub(super) fn label(self, s: &State) -> &str {
        self.setting(s).map_or("Discord server", |f| &f.label)
    }

    pub(super) fn items(self, s: &State) -> Vec<(String, String)> {
        if active(s).is_none() {
            return vec![];
        }
        if self == Self::Server {
            return s
                .integrations
                .servers
                .iter()
                .map(|g| (g.id.clone(), g.name.clone()))
                .collect();
        }
        match self.setting(s).map(|f| &f.input) {
            Some(Input::Select { options, .. }) => options.clone(),
            _ => vec![],
        }
    }

    pub(super) fn selection(self, s: &State) -> String {
        if self == Self::Server {
            return s
                .integrations
                .current()
                .map(|g| g.id.clone())
                .unwrap_or_default();
        }
        match self.setting(s).map(|f| &f.input) {
            Some(Input::Select { id, .. }) => id.clone(),
            _ => String::new(),
        }
    }

    pub(super) fn choose(self, s: &mut State, option: &str) {
        if !self.items(s).iter().any(|(id, _)| id == option) {
            return;
        }
        match self {
            Self::Server => s.integrations.choose_server(option),
            Self::Setting(section, field) => {
                if let Input::Select { id, .. } = &mut edit(s).sections[section].fields[field].input
                {
                    *id = option.into();
                }
            }
        }
    }
}

// Status messages are already summaries from the bridge. Don't print any raw
// Discord IDs, URLs or token-shaped strings if an older bridge returns one.
fn summary(value: &str) -> String {
    let mut digits = 0;
    let sensitive = value.chars().any(|c| {
        digits = if c.is_ascii_digit() { digits + 1 } else { 0 };
        digits >= 17
    });
    if sensitive
        || value.contains("://")
        || value.contains("Bearer ")
        || value
            .split_whitespace()
            .any(|part| part.len() > 55 && part.matches('.').count() >= 2)
    {
        return "Details hidden to protect private information.".into();
    }
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(250)
        .collect()
}

fn help(message: impl Into<String>) -> El {
    text(message.into())
        .font(type_::LABEL)
        .color(muted())
        .w_full()
        .wrap_anywhere()
}

fn refresh_button(s: &State) -> El {
    controls::button(
        s,
        REFRESH,
        row()
            .role("button")
            .label("Refresh")
            .focusable(true)
            .press_on_return()
            .h(40.0)
            .radius(9.0)
            .center()
            .gap(7.0)
            .px(12.0)
            .on_press(refresh)
            .child(icon(&controls::REFRESH, 15.0).color(ink()))
            .child(text("Refresh").font(type_::LABEL).color(ink())),
    )
}

fn save_button(s: &State, page: &Page) -> El {
    let conflict = page.conflict();
    let profile = active(s) == Some("profile");
    let enabled = !s.integrations.offline
        && (!profile || s.integrations.profile_task.is_none())
        && (conflict || page.form.dirty());
    let label = if conflict { "Discard draft" } else { "Save" };
    let key = if conflict {
        "integration-discard"
    } else {
        SAVE
    };
    let mut button = row()
        .key(key)
        .role("button")
        .label(label)
        .aria_disabled(!enabled)
        .h(40.0)
        .radius(9.0)
        .center()
        .px(16.0)
        .gap(7.0);
    if enabled {
        button = button.focusable(true).press_on_return();
        if conflict {
            button = controls::button(
                s,
                key,
                button.on_press(|st: &mut State| {
                    if let Some(page) = current(st)
                        && page.conflict()
                        && let Some(form) = Form::parse(&page.latest)
                    {
                        *edit(st) = form;
                    }
                }),
            );
        } else if profile {
            button = accent_button(s, button.on_press_tx(profile::save), false, key);
        } else {
            button = accent_button(s, button.on_press(save), false, key);
        }
    } else {
        button = button.fill(raised()).border(1.0, line());
    }
    let color = if !enabled {
        dim()
    } else if conflict {
        ink()
    } else {
        base()
    };
    if !conflict {
        button = button.child(icon(&controls::CHECK, 15.0).color(color));
    }
    button.child(text(label).font(type_::LABEL).color(color))
}

fn toolbar(s: &State, page: Option<&Page>) -> El {
    let panel = &s.integrations;
    let mut controls = row().w_full().center_y().gap(12.0).flex_wrap();
    if panel.current().is_some() {
        controls = controls.child(dropdown::select(s, Field::Integration(Choice::Server)));
    }
    let mut actions = row()
        .gap(9.0)
        .center_y()
        .flex_wrap()
        .child(refresh_button(s));
    if let Some(page) = page {
        if active(s) == Some("profile")
            && page.form.dirty()
            && !page.conflict()
            && panel.profile_task.is_none()
        {
            actions = actions.child(profile::cancel_button(s));
        }
        actions = actions.child(save_button(s, page));
    }
    let mut bar = card_frame(s, "integration-controls")
        .key("integration-controls")
        .child(controls.child(actions));
    let message = if active(s) == Some("profile")
        && let Some(task) = &panel.profile_task
    {
        task.status().to_owned()
    } else if panel.offline {
        panel.notice.clone()
    } else if let Some(page) = page {
        if page.conflict() {
            "The saved settings changed. Discard this draft to load the latest version.".into()
        } else if !panel.notice.is_empty() {
            panel.notice.clone()
        } else if page.form.dirty() {
            "Unsaved changes. The saved settings still apply.".into()
        } else if active(s) == Some("profile") {
            let result = summary(page.latest["lastResult"].as_str().unwrap_or_default());
            if result.is_empty() {
                "Saved profile · No pending changes".into()
            } else {
                result
            }
        } else {
            let result = summary(page.latest["lastResult"].as_str().unwrap_or_default());
            if result.is_empty() {
                "No activity yet.".into()
            } else {
                format!("Last result · {result}")
            }
        }
    } else if panel.current().is_some() {
        "This page is unavailable on this server. Update the bot and refresh.".into()
    } else {
        "No servers available. Start the bot, then refresh.".into()
    };
    let message = if s.tab == Tab::Autonomy && !panel.offline && let Some(page) = page {
        let enabled = if page.latest["settings"]["enabled"] == true { "On" } else { "Off" };
        let pending = page.latest["rows"][0]["detail"].as_str().and_then(|v| v.parse::<u32>().ok()).unwrap_or_default();
        format!("Saved · {enabled}     Pending returns · {pending}     {message}")
    } else {
        message
    };
    bar = bar.child(help(message).key("integration-status").role("status"));
    bar
}

fn field(s: &State, setting: &Setting, section: usize, index: usize) -> El {
    let choice = Choice::Setting(section, index);
    let key = choice.key(s);
    let label = &setting.label;
    let mut caption = col().grow(1.0).min_w(0.0).gap(4.0).child(
        text(label.clone())
            .font(type_::BODY)
            .color(ink())
            .w_full()
            .wrap_anywhere(),
    );
    if !setting.help.is_empty() {
        caption = caption.child(help(setting.help.clone()));
    }
    let mut group = col().w_full().gap(7.0);
    match &setting.input {
        Input::Avatar(choice) => {
            return group.child(caption).child(profile::picture(
                s,
                &key,
                choice,
                setting.original == "custom",
            ));
        }
        Input::Toggle(on) => {
            let control = switch(s, &key, *on, label, move |st| {
                if let Input::Toggle(on) = &mut edit(st).sections[section].fields[index].input {
                    *on = !*on;
                }
            })
            .press_on_return()
            .focus_ring(1.5, 2.0, s.tint.accent());
            return row()
                .w_full()
                .center_y()
                .gap(10.0)
                .child(caption)
                .child(
                    text(if *on { "On" } else { "Off" })
                        .font(type_::LABEL)
                        .color(if *on { ink() } else { muted() })
                        .w(24.0),
                )
                .child(control);
        }
        Input::Select { .. } => {
            group = group.child(dropdown::select(s, Field::Integration(choice)));
            if !setting.help.is_empty() {
                group = group.child(help(setting.help.clone()));
            }
        }
        Input::Text { edit: input, .. } | Input::Number { edit: input, .. } => {
            let box_input = text_input(input, type_::BODY)
                .key(&key)
                .label(label)
                .w_full()
                .color(ink())
                .on_edit(move |st: &mut State| {
                    match &mut edit(st).sections[section].fields[index].input {
                        Input::Text { edit, .. } | Input::Number { edit, .. } => edit,
                        _ => unreachable!("text input registered for a non-text field"),
                    }
                });
            let frame = el()
                .px(11.0)
                .radius(9.0)
                .fill(panel())
                .border(1.0, line())
                .focus_ring_for(&key, 1.5, 1.0, s.tint.accent());
            if matches!(setting.input, Input::Number { .. }) {
                group = group.child(
                    row().w_full().center_y().gap(10.0).child(caption).child(
                        frame
                            .w(88.0)
                            .h(40.0)
                            .center_y()
                            .child(box_input.single_line()),
                    ),
                );
            } else {
                let multiline = matches!(
                    setting.input,
                    Input::Text {
                        multiline: true,
                        ..
                    }
                );
                let field = if multiline {
                    frame
                        .w_full()
                        .py(10.0)
                        .min_h(68.0)
                        .child(box_input.wrap_anywhere())
                } else {
                    frame
                        .w_full()
                        .h(42.0)
                        .center_y()
                        .child(box_input.single_line())
                };
                group = group.child(caption).child(field);
                if active(s) == Some("profile") && setting.key == "nickname" {
                    group = group.child(profile::reset_name(s, input.text.is_empty()));
                }
            }
        }
    }
    if let Err(message) = setting.value() {
        group = group.child(help(message).color(s.tint.accent()).role("alert"));
    }
    group
}

fn section(s: &State, section: &Section, index: usize) -> El {
    let key = format!("integration-section-{index}");
    let mut block = card_frame(s, &key).key(key).gap(11.0).child(
        text(section.title.clone())
            .font(rune::TextStyle::new(16.0, 620.0))
            .color(ink())
            .w_full()
            .wrap_anywhere(),
    );
    if !section.description.is_empty() {
        block = block.child(help(section.description.clone()));
    }
    for (i, setting) in section.fields.iter().enumerate() {
        block = block
            .child(el().w_full().h(1.0).fill(line()))
            .child(field(s, setting, index, i));
    }
    block
}

// Shortcuts move within the same draft. No server save or navigation history
// entry is created when jumping between the autonomy sections.
fn autonomy_links(s: &State, page: &Page) -> El {
    let mut links = row().w_full().gap(7.0).center_y().flex_wrap();
    for (i, section) in page.form.sections.iter().enumerate() {
        let key = format!("autonomy-link-{i}");
        let first = Choice::Setting(i, 0).key(s);
        links = links.child(controls::button(s, &key, row()
            .h(32.0).px(11.0).radius(8.0).center()
            .role("button").label(format!("Go to {}", section.title))
            .focusable(true).press_on_return()
            .on_press_tx(move |_: &mut State, tx| {
                tx.focus(first.clone(), true);
                tx.scroll_into_view(first.clone());
            })
            .child(text(section.title.clone()).font(type_::LABEL).color(ink()))));
    }
    links
}

fn fields(s: &State, page: &Page, wide: bool) -> El {
    let sections = &page.form.sections;
    let stack = || col().w_full().gap(14.0);
    let mut body = stack();
    if wide && sections.len() > 1 {
        // Keep the keyboard order top to bottom within each column. Split once
        // by field count, so typing and toggling never move another section.
        let size = |list: &[Section]| list.iter().map(|v| 1 + v.fields.len()).sum::<usize>();
        let split = (1..sections.len())
            .min_by_key(|i| size(&sections[..*i]).abs_diff(size(&sections[*i..])))
            .unwrap();
        let mut columns = row().w_full().gap(14.0);
        for range in [0..split, split..sections.len()] {
            let mut column = col().w(0.0).grow(1.0).min_w(0.0).gap(14.0);
            for i in range {
                column = column.child(section(s, &sections[i], i));
            }
            columns = columns.child(column);
        }
        body = body.child(columns);
    } else {
        for (index, group) in sections.iter().enumerate() {
            body = body.child(section(s, group, index));
        }
    }
    if let Some(rows) = page.latest["rows"].as_array().filter(|r| !r.is_empty()) {
        let mut list = stack();
        for (index, item) in rows.iter().take(50).enumerate() {
            let label = summary(item["label"].as_str().unwrap_or_default());
            let detail = summary(item["detail"].as_str().unwrap_or_default());
            list = list.child(
                col()
                    .w_full()
                    .gap(3.0)
                    .key(format!("integration-row-{index}"))
                    .child(
                        text(label)
                            .font(type_::BODY)
                            .color(ink())
                            .w_full()
                            .wrap_anywhere(),
                    )
                    .child(help(detail)),
            );
        }
        body = body.child(card(s, "SERVER ACTIVITY", list));
    }
    body
}

fn editor(s: &State, width: f32, pinned: bool) -> El {
    let page = current(s);
    let description = page
        .and_then(|p| p.latest["description"].as_str())
        .unwrap_or_default();
    let mut body = col().w_full().gap(14.0);
    if !matches!(s.tab, Tab::Moderation | Tab::Personality) {
        let mut title = page_title(s.tab, "");
        if !description.is_empty() {
            title = title.child(
                text(description.to_owned())
                    .font(type_::BODY)
                    .color(muted())
                    .w_full()
                    .wrap_anywhere(),
            );
        }
        body = body.child(title);
    } else if !description.is_empty() {
        body = body.child(help(description));
    }
    body = crate::model_tasks::with_warnings(s, body.child(toolbar(s, page)));
    if let Some(page) = page {
        if s.tab == Tab::Autonomy {
            body = body.child(autonomy_links(s, page));
        }
        if active(s) == Some("profile") {
            body = body.child(profile::saved_names(s, page));
            if s.integrations
                .profile_task
                .as_ref()
                .is_some_and(|job| job.saving_here(s))
            {
                return body;
            }
        }
        let sections = fields(s, page, width >= 1080.0);
        if pinned {
            return body.h_full().min_h(0.0).child(
                col()
                    .key("integration-body")
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .scroll(rune::ScrollSpec::default())
                    .child(sections),
            );
        }
        body = body.child(sections);
    }
    body
}

pub(super) fn page(s: &State, (width, height): (f32, f32)) -> El {
    if width >= 900.0 && height >= 650.0 {
        editor(s, width, true)
    } else {
        col()
            .w_full()
            .h_full()
            .min_h(0.0)
            .scroll(rune::ScrollSpec::default())
            .child(editor(s, width, false))
    }
}

pub(super) fn poll_profile(s: &mut State, tx: &mut Tx) -> bool {
    profile::poll(s, tx)
}

pub(super) fn personality(s: &State, compact: bool, width: f32, reduced: bool) -> El {
    let body = if s.integrations.profile {
        editor(s, width, false)
    } else {
        personality_page(s, compact)
    };
    navigation::section_page(
        s,
        &[Destination::Character, Destination::ServerProfile],
        body,
        reduced,
    )
}

pub(super) fn moderation_page(s: &State, width: f32, reduced: bool) -> El {
    let body = if s.integrations.safety {
        editor(s, width, false)
    } else {
        moderation::page(s)
    };
    navigation::section_page(s, &[Destination::Rules, Destination::Safety], body, reduced)
}

fn demo() -> Value {
    let mut pages = Vec::new();
    for (id, name, label) in [
        ("chat", "Chat", "Answer mentions"),
        ("actions", "AI Actions", "Accept requests"),
        ("gaming", "Gaming", "Gaming commands"),
        ("events", "Events", "Allow events"),
        ("soundboard", "Soundboard", "Play sounds"),
        ("relationships", "Relationships", "Social memory"),
        ("autonomy", "Autonomy", "Enable Autonomy"),
        ("safety", "Safety", "Safety checks"),
    ] {
        pages.push(json!({
            "id":id,"title":name,"revision":"example",
            "description":"Choose how Kiku responds on this server. These sample settings are for preview only.",
            "settings":{"enabled":false,"channel":"","cooldown":30,"name":"Kiku","lines":"Welcome back!\nGood to see you."},
            "sections":[
                {"title":"Access","description":"Control where members can use this feature.","fields":[
                    {"key":"enabled","type":"toggle","label":label,"help":"Available only on this server."},
                    {"key":"channel","type":"select","label":"Channel","help":"Choose a channel for replies.",
                     "options":[{"id":"","label":"Choose a channel"},{"id":"lounge","label":"Lounge"},{"id":"studio","label":"Studio"}]},
                    {"key":"cooldown","type":"number","label":"Cooldown in seconds","help":"Wait between replies to the same person.","min":5,"max":3600}
                ]},
                {"title":"Replies","description":"Choose a display name and greetings.","fields":[
                    {"key":"name","type":"text","label":"Display name","maxLength":32},
                    {"key":"lines","type":"multiline","label":"Greetings","help":"One line per greeting.","maxLength":500}
                ]}
            ],
            "lastResult":"Sample settings loaded.",
            "rows":[{"label":"Lounge","detail":"No activity during this preview."}]
        }));
    }
    pages.push(profile::sample());
    json!({"ok":true,"servers":[{"id":"demo","name":"Demo server","pages":pages},
        {"id":"second","name":"Second server","pages":pages}]})
}

fn preview(s: &mut State, data: &Value, id: &str) {
    seed_workspace(s);
    moderation::seed(s);
    s.integrations
        .update(data, None)
        .expect("invalid preview data");
    s.integrations.safety = id == "safety";
    s.integrations.profile = id == "profile";
    if s.integrations.profile || id == "character" {
        s.tab = Tab::Personality;
        s.identity_name = "Kiku".into();
        s.name_input = TextEdit::new("Kiku");
        s.brain.set_self("Kiku");
        s.personality.loaded = true;
        s.personality.presets = ["Calm", "Curious", "Playful"]
            .into_iter()
            .map(|name| (name.to_lowercase(), name.to_owned(), None))
            .collect();
        s.personality.preset = "calm".into();
    } else if !s.integrations.safety {
        s.tab = navigation::GROUPS
            .iter()
            .flat_map(|(_, tabs)| *tabs)
            .copied()
            .find(|tab| page_id(*tab) == Some(id))
            .unwrap_or(Tab::Chat);
    }
}

fn preview_data() -> Value {
    let fixture = if cfg!(debug_assertions) {
        std::env::var_os("KIKU_INTEGRATION_FIXTURE")
    } else {
        None
    };
    fixture.map_or_else(demo, |path| {
        let bytes = std::fs::read(path).expect("cannot read integrations fixture");
        serde_json::from_slice(&bytes).expect("invalid integrations fixture")
    })
}

pub(super) fn seed(s: &mut State) {
    preview(
        s,
        &preview_data(),
        &std::env::var("KIKU_INTEGRATION_PAGE").unwrap_or_default(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Key, KeyEvent, Runtime};

    fn start(data: &Value, id: &str, size: (f32, f32)) -> Runtime<State> {
        let mut s = State::default();
        preview(&mut s, data, id);
        s.animations = false;
        let mut rt = Runtime::new(s, view, size, rune::Env::new(true, 1.0));
        rt.frame(0.0);
        rt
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
        rt.frame(time + 0.25);
    }

    fn key(rt: &mut Runtime<State>, key: Key, time: f64) {
        let mut event = KeyEvent {
            key,
            mods: Default::default(),
        };
        event.mods.alt = matches!(event.key, Key::Left | Key::Right);
        rt.key(event);
        rt.frame(time);
        rt.frame(time + 0.25);
    }

    #[test]
    fn autonomy_shortcuts_reach_sections_without_saving_or_toggling() {
        let data = preview_data();
        for size in [(430., 540.), (1150., 745.)] {
            let mut rt = start(&data, "autonomy", size);
            let last = current(&rt.state).unwrap().form.sections.len() - 1;
            let link = format!("autonomy-link-{last}");
            let target = Choice::Setting(last, 0).key(&rt.state);
            rt.update(move |_, tx| {
                tx.scroll_into_view(link.clone());
                tx.focus(link, true);
            });
            rt.frame(0.1);
            rt.frame(0.45);
            key(&mut rt, Key::Enter, 0.6);
            assert_eq!(rt.presented_focus_key(), Some(target.as_str()));
            let [_, y, _, h] = rt.presented(&target).unwrap().0;
            assert!(y > 0.0 && y + h <= size.1, "control at {y}+{h} on {size:?}");
            assert!(!current(&rt.state).unwrap().form.dirty());
            assert!(rt.state.integrations.notice.is_empty());
        }
    }

    #[test]
    fn drafts_belong_to_one_server_and_page_and_only_save_its_settings() {
        let mut data = demo();
        let mut s = State::default();
        preview(&mut s, &data, "chat");
        Choice::Setting(0, 1).choose(&mut s, "studio");
        s.tab = Tab::Events;
        Choice::Setting(0, 1).choose(&mut s, "lounge");
        Choice::Server.choose(&mut s, "second");
        assert_eq!(Choice::Setting(0, 1).selection(&s), "");
        Choice::Setting(0, 1).choose(&mut s, "studio");
        data["servers"].as_array_mut().unwrap().reverse();
        data["servers"][1]["pages"][0]["lastResult"] = "Updated".into();
        data["servers"][1]["pages"][0]["sections"][0]["fields"][1]["options"][2]["label"] =
            "Renamed".into();
        s.integrations.update(&data, None).unwrap();
        assert_eq!(Choice::Server.selection(&s), "second");
        let payload = current(&s).unwrap().request("second", "events").unwrap();
        assert_eq!(
            payload,
            json!({"page":"events","guildId":"second","revision":"example",
            "settings":{"enabled":false,"channel":"studio","cooldown":30,"name":"Kiku","lines":"Welcome back!\nGood to see you."}})
        );
        data["servers"][0]["pages"][3]["settings"] = payload["settings"].clone();
        s.integrations
            .update(&data, Some(("second", "events")))
            .unwrap();
        assert!(!current(&s).unwrap().form.dirty());
        Choice::Server.choose(&mut s, "demo");
        assert_eq!(Choice::Setting(0, 1).selection(&s), "lounge");
        s.tab = Tab::Chat;
        assert_eq!(Choice::Setting(0, 1).selection(&s), "studio");
        assert_eq!(Choice::Setting(0, 1).items(&s)[2].1, "Renamed");
        assert_eq!(current(&s).unwrap().latest["lastResult"], "Updated");
        assert!(s.integrations.update(&json!({"ok":false}), None).is_err());
        assert_eq!(Choice::Setting(0, 1).selection(&s), "studio");
    }

    #[test]
    fn revised_settings_preserve_the_draft_but_require_an_explicit_reload() {
        let mut data = demo();
        let mut rt = start(&data, "chat", (1100., 800.));
        click(&mut rt, "integration-chat-enabled", 0.1);
        data["servers"][0]["pages"][0]["revision"] = "newer".into();
        rt.update(move |st, _| st.integrations.update(&data, None).unwrap());
        rt.frame(0.5);
        let page = current(&rt.state).unwrap();
        assert!(page.form.dirty() && page.conflict());
        assert!(page.request("demo", "chat").is_err());
        assert!(rt.presented(SAVE).is_none());
        click(&mut rt, "integration-discard", 0.8);
        let page = current(&rt.state).unwrap();
        assert!(!page.form.dirty() && !page.conflict());
        assert_eq!(page.form.revision, "newer");
    }

    #[test]
    fn inputs_validate_whole_numbers_and_unicode_lengths_before_posting() {
        let mut s = State::default();
        preview(&mut s, &demo(), "gaming");
        for value in ["", "4", "5.5", "3601", "5"] {
            let Input::Number { edit: input, .. } = &mut edit(&mut s).sections[0].fields[2].input
            else {
                panic!()
            };
            input.replace_text(value);
            assert_eq!(
                current(&s).unwrap().request("demo", "gaming").is_ok(),
                value == "5"
            );
        }
        for length in [32, 33] {
            let Input::Text { edit: input, .. } = &mut edit(&mut s).sections[1].fields[0].input
            else {
                panic!()
            };
            input.replace_text("ä".repeat(length));
            assert_eq!(
                current(&s).unwrap().request("demo", "gaming").is_ok(),
                length == 32
            );
        }
        assert!(!summary("Member 12345678901234567").contains("123"));
        assert!(!summary("https://example.test/secret").contains("secret"));
        assert_eq!(summary("Game recorded."), "Game recorded.");
    }

    #[test]
    fn selecting_empty_options_keyboard_and_history_never_commit_a_draft() {
        let mut rt = start(&demo(), "chat", (1320., 980.));
        let channel = Choice::Setting(0, 1);
        click(&mut rt, "integration-chat-channel", 0.1);
        assert!(rt.state.dropdown.is_some());
        key(&mut rt, Key::End, 0.5);
        key(&mut rt, Key::Escape, 0.9);
        assert_eq!(channel.selection(&rt.state), "");
        key(&mut rt, Key::Enter, 1.3);
        key(&mut rt, Key::End, 1.7);
        key(&mut rt, Key::Enter, 2.1);
        assert_eq!(channel.selection(&rt.state), "studio");
        click(&mut rt, SERVER, 2.5);
        click(&mut rt, "integration-server-second", 2.9);
        assert_eq!(channel.selection(&rt.state), "");
        click(&mut rt, SERVER, 3.3);
        click(&mut rt, "integration-server-demo", 3.7);
        rt.update(|_, tx| tx.focus("integration-chat-enabled", true));
        rt.frame(4.0);
        key(&mut rt, Key::Enter, 4.1);
        assert_eq!(
            current(&rt.state).unwrap().form.sections[0].fields[0]
                .value()
                .unwrap(),
            true
        );
        click(&mut rt, "Moderation", 4.5);
        click(&mut rt, "moderation-Safety", 4.9);
        assert_eq!(active(&rt.state), Some("safety"));
        click(&mut rt, "integration-safety-enabled", 5.3);
        click(&mut rt, "moderation-Rules", 5.7);
        assert!(rt.presented("moderation-refresh").is_some());
        key(&mut rt, Key::Left, 6.1);
        assert_eq!(active(&rt.state), Some("safety"));
        assert!(current(&rt.state).unwrap().form.dirty());
        key(&mut rt, Key::Left, 6.5);
        key(&mut rt, Key::Left, 6.9);
        assert_eq!(active(&rt.state), Some("chat"));
        assert_eq!(channel.selection(&rt.state), "studio");
        click(&mut rt, SAVE, 7.3);
        assert!(rt.state.integrations.notice.starts_with("Demo only"));
        assert!(current(&rt.state).unwrap().form.dirty());
        key(&mut rt, Key::Right, 7.7);
        assert!(rt.presented("moderation-refresh").is_some());
    }

    #[test]
    fn missing_server_has_a_refresh_path_and_no_editable_controls() {
        let mut rt = start(&json!({"ok":true,"servers":[]}), "events", (420., 480.));
        assert!(rt.presented(REFRESH).is_some());
        assert!(rt.presented(SAVE).is_none() && rt.presented(SERVER).is_none());
        rt.update(|st, _| {
            st.integrations.update(&demo(), None).unwrap();
            Choice::Setting(0, 1).choose(st, "studio");
            st.integrations.offline = true;
            st.integrations.notice = "Retry".into();
        });
        rt.frame(0.3);
        click(&mut rt, SAVE, 0.6);
        assert_eq!(rt.state.integrations.notice, "Retry");
        assert!(current(&rt.state).unwrap().form.dirty());
    }

    #[test]
    fn captions_and_help_wrap_inside_their_cards_before_the_next_input() {
        let mut data = demo();
        let description = "A description with an identifier ".to_owned() + &"LONG_NAME_".repeat(10);
        let section = &mut data["servers"][0]["pages"][0]["sections"][0];
        section["description"] = description.clone().into();
        section["fields"][0]["help"] = description.clone().into();
        section["fields"][1]["label"] = description.clone().into();
        section["fields"][1]["help"] = description.into();
        for size in [(420., 1600.), (1360., 1030.)] {
            let baseline = start(&demo(), "chat", size);
            let expanded = start(&data, "chat", size);
            let shift =
                |key| expanded.presented(key).unwrap().0[1] - baseline.presented(key).unwrap().0[1];
            let toggle = shift("integration-chat-enabled");
            let select = shift("integration-chat-channel");
            let number = shift("integration-chat-cooldown");
            assert!(
                toggle > 15.0 && select > toggle + 15.0 && number > select + 10.0,
                "expected wrapping at {size:?}, shifts {toggle}, {select}, {number}"
            );
        }
    }

    #[test]
    fn sidebar_reaches_every_integration_and_pins_app_shortcuts_in_short_windows() {
        for size in [(420., 448.), (700., 500.), (1100., 720.)] {
            let mut rt = start(&demo(), "chat", size);
            let pinned = rt.presented("Settings").unwrap().0;
            for (i, tab) in [
                Tab::Chat,
                Tab::Actions,
                Tab::Gaming,
                Tab::Events,
                Tab::Soundboard,
                Tab::Relationships,
                Tab::Autonomy,
            ]
            .into_iter()
            .enumerate()
            {
                let t = i as f64 + 0.1;
                let key = tab.label();
                rt.update(move |_, tx| tx.scroll_into_view(key));
                rt.frame(t);
                rt.frame(t + 0.3);
                let [_, y, _, h] = rt.presented(key).unwrap().0;
                assert!(y > 0.0 && y + h <= pinned[1], "{key} at {size:?}");
                click(&mut rt, key, t + 0.4);
                assert!(rt.state.tab == tab, "{key} at {size:?}");
                assert_eq!(rt.presented("Settings").unwrap().0, pinned);
                assert!(rt.presented(REFRESH).is_some());
            }
        }
    }

    #[test]
    fn server_profile_resets_and_toggle_are_local_until_save_and_cancel_restores_all() {
        let mut rt = start(&demo(), "profile", (1180., 880.));
        assert_eq!(active(&rt.state), Some("profile"));
        let before = current(&rt.state)
            .unwrap()
            .request("demo", "profile")
            .unwrap();
        click(&mut rt, "profile-reset-name", 0.1);
        click(&mut rt, "profile-reset-avatar", 0.5);
        rt.update(|_, tx| tx.focus("integration-profile-inheritName", true));
        rt.frame(0.9);
        key(&mut rt, Key::Enter, 1.0);
        let page = current(&rt.state).unwrap();
        let body = page.request("demo", "profile").unwrap();
        assert_eq!(
            body["settings"],
            json!({"nickname":"","inheritName":false,"avatar":null})
        );
        assert_eq!(rt.state.identity_name, "Kiku");
        click(&mut rt, "profile-undo-avatar", 1.4);
        assert_eq!(
            current(&rt.state)
                .unwrap()
                .request("demo", "profile")
                .unwrap()["settings"]["avatar"],
            "custom"
        );
        click(&mut rt, "personality-Character", 1.8);
        assert!(rt.presented("identity-name").is_some());
        key(&mut rt, Key::Left, 2.2);
        assert_eq!(active(&rt.state), Some("profile"));
        assert!(current(&rt.state).unwrap().form.dirty());
        click(&mut rt, SAVE, 2.6);
        assert!(rt.state.integrations.notice.starts_with("Demo only"));
        click(&mut rt, "profile-cancel", 3.0);
        assert_eq!(
            current(&rt.state)
                .unwrap()
                .request("demo", "profile")
                .unwrap(),
            before
        );
        click(&mut rt, "integration-profile-avatar", 3.4);
        let (_, options) = rt.file_dialog().expect("server picture dialog");
        assert!(!options.add_to_recent);
        rt.resolve_file_dialog(None).unwrap();
        assert!(!current(&rt.state).unwrap().form.dirty());
        assert!(rt.state.integrations.profile_task.is_none());
    }

    #[test]
    fn nickname_limit_and_reachable_controls_at_both_widths() {
        for size in [(420., 480.), (1180., 850.)] {
            let mut rt = start(&demo(), "profile", size);
            rt.update(|st, _| {
                let Input::Text { edit, .. } = &mut edit(st).sections[0].fields[0].input else {
                    panic!()
                };
                *edit = TextEdit::new("🎧".repeat(33));
            });
            rt.frame(0.1);
            let page = current(&rt.state).unwrap();
            assert!(page.request("demo", "profile").unwrap_err().contains("32"));
            for (i, key) in [
                "personality-Character",
                "personality-Server profile",
                SERVER,
                REFRESH,
                "profile-cancel",
                SAVE,
                "integration-profile-nickname",
                "profile-reset-name",
                "integration-profile-avatar",
                "profile-reset-avatar",
                "integration-profile-inheritName",
            ]
            .iter()
            .copied()
            .enumerate()
            {
                let t = i as f64 + 0.5;
                rt.update(move |_, tx| tx.scroll_into_view(key));
                rt.frame(t);
                rt.frame(t + 0.35);
                let [x, y, w, h] = rt
                    .presented(key)
                    .unwrap_or_else(|| panic!("missing {key} at {size:?}"))
                    .0;
                assert!(
                    x > 60.
                        && y > 0.
                        && w > 0.
                        && h > 0.
                        && x + w <= size.0 + 1.
                        && y + h <= size.1 + 1.,
                    "{key} at {x},{y} {w}x{h} on {size:?}"
                );
            }
        }
    }

    // Set KIKU_INTEGRATION_FIXTURE to an anonymized GET response for testing
    // the real schema without starting the bot or loading local preferences.
    #[test]
    fn all_schema_controls_are_reachable_in_wide_and_narrow_windows() {
        let data = preview_data();
        for id in [
            "chat",
            "actions",
            "gaming",
            "events",
            "soundboard",
            "relationships",
            "autonomy",
            "safety",
        ] {
            for size in [(420.0, 480.0), (1100., 720.)] {
                let mut rt = start(&data, id, size);
                let page = current(&rt.state).unwrap_or_else(|| panic!("missing {id}"));
                assert_eq!(
                    page.request(&Choice::Server.selection(&rt.state), id)
                        .unwrap()["settings"],
                    page.latest["settings"]
                );
                let controls = page
                    .form
                    .fields()
                    .map(|f| format!("integration-{id}-{}", f.key))
                    .chain([SERVER.into(), REFRESH.into(), SAVE.into()])
                    .collect::<Vec<_>>();
                for (i, key) in controls.iter().enumerate() {
                    let t = i as f64 + 0.1;
                    let target = key.clone();
                    rt.update(move |_, tx| tx.scroll_into_view(target.clone()));
                    rt.frame(t);
                    rt.frame(t + 0.35);
                    let [x, y, w, h] = rt
                        .presented(key)
                        .unwrap_or_else(|| panic!("missing {key} at {size:?}"))
                        .0;
                    assert!(
                        x > 60.0
                            && y > 0.0
                            && w > 0.0
                            && h > 0.0
                            && x + w <= size.0 + 1.0
                            && y + h <= size.1 + 1.0,
                        "{key} at {x},{y} {w}x{h} on {size:?}"
                    );
                }
            }
        }
    }
}
