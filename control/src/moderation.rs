//! Discord voice rules. Edits stay local to the selected server until Save.
use super::*;
use serde_json::{Value, json};

const API: &str = "/api/moderation";
const ACTIONS: [(&str, &str); 5] = [
    ("off", "Off"),
    ("move", "Move to channel"),
    ("disconnect", "Disconnect"),
    ("mute", "Server mute"),
    ("deafen", "Server deafen"),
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
}

struct Server {
    id: String,
    name: String,
    channels: Vec<(String, String)>,
    last_result: String,
    draft: Draft,
}

struct Draft {
    rules: [Rule; 2],
    preview: bool,
    cooldown: u64,
    dirty: bool,
}

struct Rule {
    action: String,
    channel: String,
    phrases: TextEdit,
}

impl Rule {
    fn parse(rule: &Value) -> Self {
        let phrases = rule["phrases"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        Self {
            action: rule["action"].as_str().unwrap_or("off").into(),
            channel: rule["channelId"].as_str().unwrap_or_default().into(),
            phrases: TextEdit::new(phrases),
        }
    }

    fn payload(&self) -> Value {
        let phrases: Vec<_> = self
            .phrases
            .text
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        json!({
            "action": self.action,
            "phrases": phrases,
            "channelId": if self.action == "move" { self.channel.as_str() } else { "" },
        })
    }
}

impl Server {
    fn payload(&self) -> Result<Value, String> {
        for rule in &self.draft.rules {
            if rule.action == "move" && !self.channels.iter().any(|(id, _)| id == &rule.channel) {
                return Err("Choose a destination for each move action.".into());
            }
        }
        Ok(json!({"guildId": self.id, "settings": {
            "previewOnly": self.draft.preview,
            "cooldownSeconds": self.draft.cooldown,
            "funny": self.draft.rules[0].payload(),
            "serious": self.draft.rules[1].payload(),
        }}))
    }
}

impl Moderation {
    fn current(&self) -> Option<&Server> {
        self.servers.get(self.selected)
    }

    fn edit(&mut self) -> &mut Draft {
        self.notice.clear();
        let draft = &mut self.servers[self.selected].draft;
        draft.dirty = true;
        draft
    }

    // Both GET and POST return the server list, which can change order. Never
    // attach a draft to a different server or overwrite another server's edits.
    fn update(&mut self, data: &Value, saved: Option<&str>) {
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
                Some(Server {
                    id: id.into(),
                    name: s["name"].as_str()?.into(),
                    channels: s["voiceChannels"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|c| {
                            Some((c["id"].as_str()?.into(), c["name"].as_str()?.into()))
                        })
                        .collect(),
                    last_result: s["lastResult"].as_str().unwrap_or_default().into(),
                    draft: drafts.remove(id).unwrap_or_else(|| Draft {
                        rules: [
                            Rule::parse(&settings["funny"]),
                            Rule::parse(&settings["serious"]),
                        ],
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
    if st.brain_ui.dev {
        return;
    }
    match bridge::get_private(API) {
        Ok(data) => st.moderation.update(&data, None),
        Err(error) => st.moderation.notice = format!("Could not refresh rules. {error}"),
    }
}

fn save(st: &mut State) {
    let panel = &mut st.moderation;
    let Some(server) = panel.current() else {
        return;
    };
    let id = server.id.clone();
    if st.brain_ui.dev {
        panel.notice = "Demo only. No changes were saved.".into();
        return;
    }
    match server.payload().and_then(|body| bridge::post(API, &body)) {
        Ok(data) => panel.update(&data, Some(&id)),
        Err(error) => panel.notice = format!("Rules not saved. {error}"),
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
    Action(Kind),
    Channel(Kind),
}

impl Choice {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Server => "moderation-server",
            Self::Cooldown => "moderation-cooldown",
            Self::Action(Kind::Funny) => "funny-action",
            Self::Action(Kind::Serious) => "serious-action",
            Self::Channel(Kind::Funny) => "funny-channel",
            Self::Channel(Kind::Serious) => "serious-channel",
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Server => "Discord server",
            Self::Cooldown => "Cooldown per speaker",
            Self::Action(Kind::Funny) => "Funny action",
            Self::Action(Kind::Serious) => "Serious action",
            Self::Channel(_) => "Destination channel",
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
            Self::Cooldown => [10, 30, 60, 120, 300]
                .map(|n| (n.to_string(), format!("{n} seconds")))
                .into(),
            Self::Action(_) => ACTIONS.map(|(id, name)| (id.into(), name.into())).into(),
            Self::Channel(kind) if server.draft.rules[kind as usize].action == "move" => {
                server.channels.clone()
            }
            Self::Channel(_) => Vec::new(),
        }
    }

    pub(super) fn selection(self, s: &State) -> String {
        let Some(server) = s.moderation.current() else {
            return String::new();
        };
        match self {
            Self::Server => server.id.clone(),
            Self::Cooldown => server.draft.cooldown.to_string(),
            Self::Action(kind) => server.draft.rules[kind as usize].action.clone(),
            Self::Channel(kind) => {
                let id = &server.draft.rules[kind as usize].channel;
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
        let Some(index) = self.items(st).iter().position(|(key, _)| key == id) else {
            return;
        };
        let panel = &mut st.moderation;
        match self {
            Self::Server => {
                panel.selected = index;
                panel.notice.clear();
            }
            Self::Cooldown => {
                if let Ok(n) = id.parse() {
                    panel.edit().cooldown = n;
                }
            }
            Self::Action(kind) => panel.edit().rules[kind as usize].action = id.into(),
            Self::Channel(kind) => panel.edit().rules[kind as usize].channel = id.into(),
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

fn rule_card(s: &State, draft: &Draft, kind: Kind) -> El {
    let (title, key, label, description) = match kind {
        Kind::Funny => (
            "FUNNY",
            "funny-phrases",
            "Funny phrases",
            "The entire utterance must match a phrase.",
        ),
        Kind::Serious => (
            "SERIOUS",
            "serious-phrases",
            "Serious phrases",
            "Matches whole words anywhere. Takes priority.",
        ),
    };
    let rule = &draft.rules[kind as usize];
    let mut body = col()
        .w_full()
        .gap(10.0)
        .child(hint(description))
        .child(
            el().w_full()
                .h(38.0)
                .px(10.0)
                .radius(9.0)
                .fill(panel())
                .border(1.0, line())
                .center_y()
                .child(
                    text_input(&rule.phrases, type_::BODY)
                        .key(key)
                        .label(label)
                        .color(ink())
                        .w_full()
                        .single_line()
                        .on_edit(move |st: &mut State| {
                            &mut st.moderation.edit().rules[kind as usize].phrases
                        }),
                ),
        )
        .child(Choice::Action(kind).select(s));
    if rule.action == "move" {
        body = body.child(Choice::Channel(kind).select(s));
    }
    col().min_w(258.0).grow(1.0).child(card(s, title, body))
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
                    "Use Refresh to see the last match. Preview leaves Discord unchanged."
                } else {
                    "Live actions affect only the speaker. Quotes and recognition errors can also match."
                })),
        )
        .child(switch(
            s,
            "moderation-preview",
            draft.preview,
            "Preview only",
            |st| {
                let draft = st.moderation.edit();
                draft.preview = !draft.preview;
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
            .on_press(save)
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
    let mut page = col().w_full().gap(14.0);
    if s.duplex && !s.asr_sidecar {
        page = page.child(hint(
            "Voice rules need transcription. For speech-to-speech, enable transcription in Settings → Voice.",
        ));
    }
    page = page
        .child(card(
            s,
            "VOICE MODERATION",
            col()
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
                .child(preview),
        ))
        .child(hint(
            "Separate up to 12 phrases with commas. Use 2–64 characters per phrase.",
        ))
        .child(
            row()
                .w_full()
                .flex_wrap()
                .gap(14.0)
                .child(rule_card(s, draft, Kind::Funny))
                .child(rule_card(s, draft, Kind::Serious)),
        );
    if draft
        .rules
        .iter()
        .any(|r| matches!(r.action.as_str(), "mute" | "deafen"))
    {
        page = page.child(hint(
            "Server mute and deafen stay in effect until a moderator clears them in Discord.",
        ));
    }
    page.child(
        row()
            .w_full()
            .gap(10.0)
            .center_y()
            .flex_wrap()
            .child(col().grow(1.0).min_w(158.0).child(hint(status)))
            .child(refresh_button)
            .child(save_button),
    )
}

pub(super) fn seed(st: &mut State) {
    st.brain_ui.dev = true;
    st.tab = Tab::Settings;
    st.settings_section = SettingsSection::Moderation;
    st.moderation.update(&json!({"servers":[{
        "id":"demo","name":"Demo server",
        "voiceChannels":[{"id":"lounge","name":"Lounge"},{"id":"quiet","name":"Quiet room"}],
        "settings":{
            "previewOnly":true,"cooldownSeconds":60,
            "funny":{"action":"move","channelId":"quiet","phrases":["Kiku Abflug","Kiku eject me"]},
            "serious":{"action":"mute","channelId":"","phrases":["du Idiot","you idiot"]}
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
        Choice::Action(Kind::Funny).choose(&mut s, "move");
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
        assert_eq!(body["settings"]["cooldownSeconds"], 120);
        assert_eq!(body["settings"]["funny"]["action"], "off");
        assert_eq!(body["settings"]["funny"]["channelId"], "");
        s.moderation.update(&json!({"servers":[b, a]}), Some("b"));
        assert_eq!(Choice::Server.selection(&s), "b");
        assert!(!s.moderation.current().unwrap().draft.dirty);
        Choice::Server.choose(&mut s, "a");
        let body = s.moderation.current().unwrap().payload().unwrap();
        assert_eq!(
            body["settings"]["funny"],
            json!({
                "action":"move", "channelId":"lounge", "phrases":["Abflug", "eject me"]
            })
        );
        assert_eq!(body["settings"]["cooldownSeconds"], 60);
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
        click(&mut rt, "funny-action", 2.6);
        click(&mut rt, "funny-action-off", 3.1);
        assert!(rt.presented("funny-channel").is_none());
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
                "funny-phrases",
                "funny-action",
                "funny-channel",
                "serious-phrases",
                "serious-action",
                "moderation-refresh",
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
}
