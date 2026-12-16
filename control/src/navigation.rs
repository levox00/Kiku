//! A destination is a page (including its selected section), never an action.
//! History must not replay joins, saves, downloads or tests.
use super::*;
use rune::{Key, KeyEvent, TextStyle};

pub(super) static PHONE: Icon = Icon {
    name: "call-handset",
    view: 24.0,
    body: r#"<path d="M5 3h3l2 5-2.6 2.2a15 15 0 0 0 6.4 6.4L16 14l5 2v3c0 1.5-1 2.2-2.5 2C10 20 4 14 3 5.5 2.8 4 3.5 3 5 3Z" stroke="currentColor" fill="none" stroke-width="1.7" stroke-linejoin="round"/>"#,
};
pub(super) static HANG_UP: Icon = Icon {
    name: "end-call",
    view: 24.0,
    body: r#"<path d="M3 16c-1 0-1.6-.9-1.2-2.5C3 9 7 8 12 8s9 1 10.2 5.5C22.6 15.1 22 16 21 16h-4l-1-3.8a17 17 0 0 0-8 0L7 16Z" stroke="currentColor" fill="none" stroke-width="1.7" stroke-linejoin="round"/>"#,
};
pub(super) static SERVERS: Icon = Icon {
    name: "model-workers",
    view: 20.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"><rect x="2.5" y="3" width="15" height="5.6" rx="1.5"/><rect x="2.5" y="11.4" width="15" height="5.6" rx="1.5"/><path d="M5.5 5.8h.6m-.6 8.4h.6"/></g>"#,
};
pub(super) static MESSAGE: Icon = Icon {
    name: "dialog-bubble",
    view: 20.0,
    body: r#"<path d="M6 3h8q3.5 0 3.5 3.5v5Q17.5 15 14 15H9l-5 3v-3.5Q2.5 14 2.5 12V6.5Q2.5 3 6 3Zm.4 5h7.2m-7.2 3H11" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};
pub(super) static ARROW: Icon = Icon {
    name: "destination-arrow",
    view: 16.0,
    body: r#"<path d="M2.5 8h11m-4.6-4.6L13.5 8l-4.6 4.6" stroke="currentColor" fill="none" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub(super) static EJECT: Icon = Icon {
    name: "model-eject",
    view: 16.0,
    body: r#"<path d="m2 10 6-7 6 7H2Zm.5 3h11" stroke="currentColor" fill="none" stroke-width="1.3" stroke-linejoin="round" stroke-linecap="round"/>"#,
};
static PALETTE: Icon = Icon {
    name: "interface-tint",
    view: 20.0,
    body: r#"<path d="M10 2a8 8 0 1 0 0 16c2 0 1.8-1.6 1-2.6-1-1.3-.1-3.1 2-3.1h1.7c2 0 3.3-1.6 3.3-3.8C18 5 14.5 2 10 2Z" stroke="currentColor" stroke-width="1.4" fill="none"/><g fill="currentColor"><circle cx="6" cy="10" r="1.2"/><circle cx="8.5" cy="6.4" r="1.2"/><circle cx="13" cy="7" r="1.2"/></g>"#,
};
static BACK: Icon = Icon {
    name: "page-back",
    view: 16.0,
    body: r#"<path d="m10 3-5 5 5 5" stroke="currentColor" fill="none" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub(super) const GROUPS: &[(&str, &[Tab])] = &[
    ("WORKSPACE", &[Tab::Overview, Tab::Call, Tab::Models, Tab::Voices]),
    ("DISCORD", &[Tab::Moderation, Tab::Chat, Tab::Actions, Tab::Gaming, Tab::Events, Tab::Soundboard]),
    ("COMPANION", &[Tab::Brain, Tab::Personality, Tab::Autonomy, Tab::Relationships, Tab::Waifu]),
    ("TOOLS", &[Tab::TestCenter]),
    ("APP", &[Tab::Settings, Tab::Logs]),
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Destination {
    Page(Tab),
    Voices(bool),
    Models(bool),
    ModelTask(model_tasks::Task),
    ApiModels(Option<model_tasks::Task>),
    Rules,
    Safety,
    Character,
    ServerProfile,
    Settings(SettingsSection),
    Tests(TestCenterView),
}

use Destination::*;

impl Destination {
    pub(super) fn page(s: &State, tab: Tab) -> Self {
        match tab {
            Tab::Moderation if s.integrations.safety => Safety,
            Tab::Moderation => Rules,
            Tab::Personality if s.integrations.profile => ServerProfile,
            Tab::Personality => Character,
            Tab::Voices if s.lab.has_presets() => Voices(s.lab.voices),
            Tab::Models if s.conversation.open => ApiModels(s.model_task),
            Tab::Models if s.lab.open && s.lab.installed() => Models(true),
            Tab::Models => s.model_task.map(ModelTask).unwrap_or(Models(false)),
            Tab::Settings => Settings(s.settings_section),
            Tab::TestCenter => Tests(s.test_center_view),
            _ => Page(tab),
        }
    }

    fn tab(self) -> Tab {
        match self {
            Page(tab) => tab,
            Voices(_) => Tab::Voices,
            Models(_) | ApiModels(_) | ModelTask(_) => Tab::Models,
            Rules | Safety => Tab::Moderation,
            Character | ServerProfile => Tab::Personality,
            Settings(_) => Tab::Settings,
            Tests(_) => Tab::TestCenter,
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Page(t) => t.label(),
            Voices(true) => "Lab voices",
            Voices(false) => "Live voices",
            ApiModels(_) => "API models",
            Models(true) => "Lab builds",
            Models(false) => "Library",
            ModelTask(task) => task.label(),
            Rules => "Rules",
            Safety => "Safety",
            Character => "Character",
            ServerProfile => "Server profile",
            Settings(SettingsSection::Appearance) => "Appearance",
            Settings(SettingsSection::Connection) => "Connection",
            Settings(SettingsSection::Voice) => "Voice",
            Settings(SettingsSection::ApiKeys) => "API keys",
            Settings(SettingsSection::Runtime) => "Runtime",
            Settings(SettingsSection::Debug) => "Debug",
            Tests(TestCenterView::VoiceTest) => "Voice speed test",
            Tests(TestCenterView::LoadedModels) => "Loaded models",
        }
    }

    pub(super) fn glyph(self) -> &'static Icon {
        match self {
            Page(t) => tab_icon(t),
            Voices(_) => tab_icon(Tab::Voices),
            Models(_) | ApiModels(_) => tab_icon(Tab::Models),
            ModelTask(task) => task.icon(),
            Rules => &moderation::SHIELD,
            Safety => &integrations::SAFETY,
            Character => &ICON_PERSONALITY,
            ServerProfile => &integrations::SERVER_PROFILE,
            Settings(SettingsSection::Appearance) => &PALETTE,
            Settings(SettingsSection::Connection) => &ICON_DUPLEX,
            Settings(SettingsSection::Voice) => &ICON_VOICE,
            Settings(SettingsSection::ApiKeys) => &integrations::SAFETY,
            Settings(SettingsSection::Runtime) => &controls::CPU,
            Settings(SettingsSection::Debug) => &ICON_LOGS,
            Tests(TestCenterView::VoiceTest) => &ICON_TEST_CENTER,
            Tests(TestCenterView::LoadedModels) => &SERVERS,
        }
    }

    fn show(self, s: &mut State) {
        s.tint.clear_preview();
        s.dropdown = None;
        s.model_group_info = None;
        s.history.hint = None;
        if s.conversation.open && !matches!(self,ApiModels(_)) && self.tab()==Tab::Models {
            conversation::close(s);
        }
        s.tab = self.tab();
        api_keys::navigate(s, self == Settings(SettingsSection::ApiKeys));
        channel_debug::navigate(s,self==Settings(SettingsSection::Debug));
        match self {
            Voices(lab) => s.lab.show_tab(true,lab),
            Models(lab) => { s.conversation.open=false; s.model_task=None; s.lab.show_tab(false,lab); }
            ModelTask(task) => { s.conversation.open=false; s.lab.show_tab(false,false); s.model_task=Some(task); }
            ApiModels(origin) => conversation::open(s,origin),
            Settings(section) => s.settings_section = section,
            Tests(view) => s.test_center_view = view,
            Rules | Safety => integrations::show_moderation(s, self == Safety),
            Character => s.integrations.profile = false,
            ServerProfile => {
                s.integrations.profile = true;
                integrations::refresh(s);
            }
            Page(tab) if integrations::page_id(tab).is_some() => integrations::refresh(s),
            _ => {}
        }
        if s.brain_ui.dev {
            return;
        }
        match self {
            Voices(_) | Page(Tab::Voices) => refresh_tts(s),
            Tests(TestCenterView::LoadedModels) => refresh_resident(s),
            Tests(TestCenterView::VoiceTest) => refresh_test_studio(s),
            _ => {}
        }
    }

    pub(super) fn visit(self, s: &mut State) {
        let current = Self::page(s, s.tab);
        let next = if let Page(tab) = self {
            Self::page(s, tab)
        } else {
            self
        };
        if current != next {
            let history = &mut s.history;
            if history.back.len() >= 32 {
                history.back.remove(0);
            }
            history.back.push(current);
            history.forward.clear();
        }
        next.show(s);
    }
}

#[derive(Default)]
pub(super) struct History {
    back: Vec<Destination>,
    forward: Vec<Destination>,
    hint: Option<&'static str>,
}

pub(super) fn leave_picker(s:&mut State) {
    if !s.conversation.open {return;}
    let dest=Destination::ModelTask(s.model_task.unwrap_or(model_tasks::Task::Overview));
    if s.history.back.last()==Some(&dest){s.history.back.pop();}
    dest.show(s);
}

fn step(s: &mut State, forward: bool) {
    let current = Destination::page(s, s.tab);
    let h = &mut s.history;
    let (from, to) = if forward {
        (&mut h.forward, &mut h.back)
    } else {
        (&mut h.back, &mut h.forward)
    };
    if let Some(next) = from.pop() {
        to.push(current);
        next.show(s);
    }
}

pub(super) fn keyboard(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if s.discord.dialog || updates::visible(s) || moderation::permissions_open(s) { return false; }
    if s.dropdown.is_some() {
        return dropdown::keyboard(s, event, tx);
    }
    if event.key == Key::Escape && waifu::call_view::visible(s) {
        if !tx.key_repeat() {
            waifu::call_view::dismiss(s, tx);
        }
        return true;
    }
    if event.mods.alt
        && !event.mods.ctrl
        && !event.mods.shift
        && matches!(event.key, Key::Left | Key::Right)
    {
        if !tx.key_repeat() {
            step(s, event.key == Key::Right);
        }
        return true;
    }
    false
}

pub(super) fn history_buttons(s: &State) -> El {
    let mut arrows = row().center_y().gap(2.0);
    for (forward, key, title, to) in [
        (false, "history-back", "Back", s.history.back.last()),
        (true, "history-forward", "Forward", s.history.forward.last()),
    ] {
        let mut arrow = el()
            .size(30.0, 30.0)
            .center()
            .radius(7.0)
            .key(key)
            .label(title)
            .role("button")
            .aria_disabled(to.is_none())
            .child(
                icon(&BACK, 16.0)
                    .rotate(if forward { std::f32::consts::PI } else { 0.0 })
                    .color(if to.is_some() {
                        ink()
                    } else {
                        dim().alpha(0.55)
                    }),
            );
        if let Some(target) = to {
            arrow = pressable(arrow)
                .focusable(true)
                .focus_ring(1.0, 1.0, s.tint.accent())
                .label(format!("{title} to {}", target.label()))
                .on_hover_change(move |st: &mut State, inside, _| hint(st, key, inside))
                .on_press(move |st: &mut State| step(st, forward));
        }
        arrows = arrows.child(arrow);
    }
    arrows
}

pub(super) fn hint(s: &mut State, key: &'static str, inside: bool) {
    if inside {
        s.history.hint = Some(key);
    } else if s.history.hint == Some(key) {
        s.history.hint = None;
    }
}

pub(super) fn tooltip(s: &State, rail: bool) -> El {
    let Some(key) = s.history.hint.filter(|_| s.dropdown.is_none()) else {
        return el();
    };
    let (side, label) = match key {
        "history-back" | "history-forward" => {
            let (title, to) = if key == "history-back" {
                ("Back", s.history.back.last())
            } else {
                ("Forward", s.history.forward.last())
            };
            let Some(to) = to else { return el() };
            (rune::Side::Bottom, format!("{title} to {}", to.label()))
        }
        _ if rail => (
            rune::Side::Right,
            if key == "resident-nav" {
                "Loaded models"
            } else {
                key
            }
            .to_string(),
        ),
        _ => return el(),
    };
    el().key("nav-tip")
        .role("tooltip")
        .anchored_fit(key, side, rune::Align::Center, 8.0)
        .radius(7.0)
        .px(10.0)
        .py(7.0)
        .fill(raised())
        .border(1.0, rim())
        .shadow(4.0, 14.0, base().alpha(0.65))
        .child(text(label).font(type_::LABEL).color(ink()))
}

// Changing sections replaces just the scroll area so the title and tabs stay put.
pub(super) fn section_page(s: &State, choices: &[Destination], body: El, reduced: bool) -> El {
    let current = Destination::page(s, s.tab);
    col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .gap(14.0)
        .child(title(s.tab, ""))
        .child(sections(s, choices))
        .child(
            col()
                .key(format!("section-{}", current.label()))
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(rune::ScrollSpec::default())
                .transition(page_transition(reduced || !s.animations))
                .transition_motion(
                    Curve::tween(0.20, Easing::EASE_OUT),
                    Curve::tween(0.10, Easing::EASE_IN),
                )
                .child(if s.tab == Tab::TestCenter && model_tasks::needs_setup(s) {
                    model_tasks::with_warnings(s, col().w_full().gap(10.)).child(body)
                } else { body }),
        )
}

// All sections share a baseline. Only the current section has an underline.
// Wrap whole tabs on the rail when the labels do not fit in one row.
fn sections(s: &State, choices: &[Destination]) -> El {
    let current = Destination::page(s, s.tab);
    let mut group = row().w_full().gap(6.0).flex_wrap();
    for &dest in choices {
        let active = dest == current;
        let fg = if active { s.tint.accent() } else { muted() };
        let prefix = match dest {
            Settings(_) => "settings",
            Rules | Safety => "moderation",
            Character | ServerProfile => "personality",
            _ => "test-center",
        };
        let key = format!("{prefix}-{}", dest.label());
        let tab = pressable(
            col()
                .key(key)
                .label(dest.label())
                .role("tab")
                .checked(active)
                .focusable(true)
                .press_on_return()
                .focus_ring(1.0, 1.0, s.tint.accent())
                .radius(6.0),
        )
        .press_scale(0.985)
        .on_press(move |st: &mut State| dest.visit(st))
        .child(
            row()
                .h(35.0)
                .px(10.0)
                .gap(7.0)
                .center()
                .child(icon(dest.glyph(), 16.0).color(fg))
                .child(
                    text(dest.label())
                        .font(TextStyle::new(13.0, if active { 630.0 } else { 510.0 }))
                        .color(fg),
                ),
        )
        .child(el().h(2.0).w_full().radius(1.0).fill(if active {
            s.tint.accent()
        } else {
            line().alpha(0.0)
        }));
        group = group.child(tab);
    }
    col()
        .role("tablist")
        .label(s.tab.label())
        .w_full()
        .child(group)
        .child(el().w_full().h(1.0).fill(line()))
}

pub(super) fn link(s: &State, key: &str, dest: Destination) -> El {
    let label = dest.label();
    let mut button = row()
        .radius(8.0)
        .h(32.0)
        .center()
        .gap(7.0)
        .px(10.0)
        .role("button")
        .label(format!("Open {label}"))
        .focusable(true)
        .on_press(move |st: &mut State| dest.visit(st))
        .child(icon(dest.glyph(), 16.0).color(s.tint.accent()))
        .child(text(label).font(type_::LABEL).color(ink()));
    button = button.child(icon(&ARROW, 13.0).color(muted()));
    controls::button(s, key, button)
}

pub(super) fn title(tab: Tab, subtitle: &str) -> El {
    let mut heading = row().w_full().gap(10.0).center_y()
        .child(icon(tab_icon(tab), 24.0).color(ink()))
        .child(text(tab.label()).font(TextStyle::new(24.0, 650.0)).color(ink()));
    if tab == Tab::Settings {
        heading = heading.child(
            row().px(9.0).h(24.0).center().radius(7.0).fill(raised()).border(1.0, line())
                .child(text(updates::current()).key("settings-version").font(type_::LABEL).color(muted())),
        );
    }
    let mut stack = col().w_full().gap(4.0).child(heading);
    if !subtitle.is_empty() {
        stack = stack.child(
            text(subtitle.to_owned())
                .font(type_::BODY)
                .color(muted())
                .w_full()
                .max_lines(3),
        );
    }
    stack
}

pub(super) fn nav_item(tab: Tab, s: &State, rail: bool, height: f32, idle: bool) -> El {
    let active = s.tab == tab;
    let key = tab.label();
    let tint = s.tint.accent();
    let mut body = row().w_full().h_full().center().gap(11.0);
    if !rail {
        body = body.px(12.0).justify_start();
    }
    let nav_key = format!("nav-body-{key}");
    let spot = if idle {
        mouse::local(s, &nav_key)
    } else {
        mouse::Spot::default()
    };
    let width = if rail { 48.0 } else { 190.0 };
    let near = spot.proximity([width * 0.5, height * 0.5], [width * 1.2, height * 1.15]);
    let fg = if active {
        ink()
    } else {
        muted().mix(ink(), near)
    };
    body = body
        .key(nav_key.clone())
        .child(icon(tab_icon(tab), 22.0).color(if active { tint } else { fg }));
    if !rail {
        body = body.child(
            text(key)
                .font(TextStyle::new(15.0, if active { 650.0 } else { 520.0 }))
                .color(fg),
        );
        if tab == Tab::Waifu && s.waifu.camera() {
            body = body.child(el().grow(1.0)).child(icon(&waifu::CAMERA,15.0).color(tint).label("Camera on"));
        }
        if tab == Tab::Call && s.joined {
            body = body
                .child(el().grow(1.0))
                .child(el().size(6.0, 6.0).radius(3.0).fill(tint));
        }
    }
    if tab == Tab::Models && model_tasks::needs_setup(s) {
        let marker = el().size(16.,16.).radius(8.).center().fill(ink())
            .key("model-warning-marker").label("Model assignment needs attention")
            .child(text("!").font(type_::LABEL).color(base()));
        body = if rail { body.child(marker.absolute(30.,1.)) }
            else { body.child(el().grow(1.)).child(marker) };
    }
    if rail && tab==Tab::Waifu && s.waifu.camera() {
        body=body.child(icon(&waifu::CAMERA,12.0).absolute(27.0,1.0).color(tint).label("Camera on"));
    }
    let mut button = pressable(
        el().key(key)
            .role("button")
            .label(key)
            .checked(active)
            .focusable(true)
            .press_on_return()
            .w_full()
            .h(height)
            .radius(9.0),
    )
    .press_scale(0.985)
    .focus_ring(1.0, 1.0, tint)
    .on_hover_change(move |st: &mut State, inside, _| {
        if rail {
            hint(st, key, inside)
        }
    })
    .on_press(move |st: &mut State| Page(tab).visit(st));
    if active {
        button = button
            .fill(tint.alpha(0.10))
            .border(1.0, tint.alpha(0.13))
            .shader(controls::finish(
                s,
                &nav_key,
                controls::Finish::Graphite,
                9.0,
                idle,
            ))
            .child(
                el().absolute(0.0, (height - 17.0) * 0.5)
                    .size(3.0, 17.0)
                    .radius(1.5)
                    .fill(tint),
            );
    }
    button.child(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::Runtime;
    fn workspace(size: (f32, f32)) -> Runtime<State> {
        let mut state = State::default();
        seed_workspace(&mut state);
        let mut rt = Runtime::new(state, view, size, rune::Env::new(true, 1.0));
        rt.frame(0.0);
        rt
    }
    fn click(rt: &mut Runtime<State>, key: &str, t: f64) {
        let [x, y, w, h] = rt
            .presented(key)
            .unwrap_or_else(|| panic!("missing {key}"))
            .0;
        rt.pointer_move(x + w / 2.0, y + h / 2.0);
        rt.pointer_down(x + w / 2.0, y + h / 2.0);
        rt.pointer_up(x + w / 2.0, y + h / 2.0);
        rt.frame(t);
        rt.frame(t + 0.3);
    }
    fn alt(rt: &mut Runtime<State>, key: Key, t: f64) {
        let mut event = KeyEvent {
            key,
            mods: Default::default(),
        };
        event.mods.alt = true;
        rt.key(event);
        rt.frame(t);
        rt.frame(t + 0.3);
    }
    #[test]
    fn history_recalls_the_actual_section_without_replaying_actions() {
        let mut rt = workspace((1100., 720.));
        click(&mut rt, "overview-loaded-models", 0.1);
        assert!(rt.presented("loaded-models-card").is_some());
        click(&mut rt, "test-center-Voice speed test", 0.6);
        assert!(rt.presented("test-dialog").is_some());
        click(&mut rt, "history-back", 1.1);
        assert!(rt.presented("loaded-models-card").is_some());
        alt(&mut rt, Key::Left, 1.6);
        assert!(rt.state.tab == Tab::Overview);
        alt(&mut rt, Key::Right, 2.1);
        assert!(rt.presented("loaded-models-card").is_some());
        click(&mut rt, "history-forward", 2.6);
        assert!(rt.presented("test-dialog").is_some());
        assert!(!rt.state.joined && rt.state.test_status["running"] == false);
    }
    #[test]
    fn moderation_is_a_discord_page_and_keeps_settings_history_separate() {
        let mut rt = workspace((1100., 720.));
        click(&mut rt, "Settings", 0.1);
        click(&mut rt, "settings-Voice", 0.6);
        assert!(rt.presented("settings-Moderation").is_none());
        click(&mut rt, "Moderation", 1.1);
        assert!(rt.state.tab == Tab::Moderation);
        assert!(rt.presented("moderation-refresh").is_some());
        assert!(rt.presented("settings-Voice").is_none());
        assert_eq!(Page(Tab::Moderation).glyph().name, moderation::SHIELD.name);
        alt(&mut rt, Key::Left, 1.6);
        assert!(rt.state.tab == Tab::Settings && rt.presented("asr-sidecar").is_some());
        alt(&mut rt, Key::Right, 2.1);
        assert!(rt.state.tab == Tab::Moderation && !rt.state.joined);
        click(&mut rt, "Settings", 2.6);
        assert!(rt.presented("asr-sidecar").is_some());
    }

    #[test]
    fn moderation_opens_from_the_keyboard_with_tint_and_motion_off() {
        let mut rt = workspace((1100., 720.));
        click(&mut rt, "Settings", 0.1);
        click(&mut rt, "tint-#BCA4FF", 0.6);
        rt.update(|s, tx| {
            s.animations = false;
            tx.focus("Moderation", true);
        });
        rt.frame(1.1);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Default::default(),
        });
        rt.frame(1.2);
        assert!(rt.state.tab == Tab::Moderation);
        assert!(rt.presented("moderation-refresh").is_some());
        alt(&mut rt, Key::Left, 1.5);
        assert!(rt.presented("tint-field").is_some());
    }

    #[test]
    fn discord_and_app_pages_fit_above_the_pinned_shortcut() {
        // On a narrow Windows frame the 32 px title bar sits above the app.
        for size in [
            (420., 448.),
            (700., 500.),
            (860., 670.),
            (1100., 720.),
            (1280., 800.),
            (1320., 840.),
        ] {
            let mut rt = workspace(size);
            let bottom = rt.presented("resident-nav").unwrap().0[1];
            let mut previous = 0.0;
            for key in ["Overview", "Call", "Models", "Voices", "Settings", "Logs"] {
                let [_, y, _, h] = rt
                    .presented(key)
                    .unwrap_or_else(|| panic!("missing {key} at {size:?}"))
                    .0;
                assert!(
                    y >= previous && y + h <= bottom - 4.0,
                    "{key} at {size:?} spans {y}..{} above {bottom}",
                    y + h
                );
                previous = y + h;
            }
            click(&mut rt, "Logs", 0.1);
            assert!(rt.state.tab == Tab::Logs);
            let pinned=rt.presented("Settings").unwrap().0;
            rt.update(|_,tx|tx.scroll_into_view("Moderation"));
            rt.frame(0.7);
            rt.frame(1.2);
            let [_,y,_,h]=rt.presented("Moderation").unwrap().0;
            assert!(y>0.0 && y+h<=pinned[1],"{size:?} {y} {h}");
            assert_eq!(rt.presented("Settings").unwrap().0,pinned);
            click(&mut rt, "Moderation", 1.4);
            assert!(rt.state.tab == Tab::Moderation);
        }
    }

    #[test]
    fn microphone_picker_and_call_mode_stay_in_sync() {
        for size in [(520.,780.), (1280.,850.)] {
            let mut rt=workspace(size);
            rt.update(|s,_|local_call::preview(s));
            rt.frame(0.1);
            assert!(call_action(&rt.state)==CallAction::Local);
            assert!(rt.presented("refresh-channels").is_none());
            click(&mut rt,"local-microphone",0.6);
            click(&mut rt,"local-microphone-wasapi:demo",1.);
            assert_eq!(rt.state.local.device,"wasapi:demo");
            click(&mut rt,"mode-discord",1.5);
            assert!(rt.presented("local-microphone").is_none());
            assert!(rt.presented("refresh-channels").is_some());
            click(&mut rt,"mode-local",2.);
            rt.update(|s,_|{
                s.joined=true;
                apply_call(s,&serde_json::json!({"local":true,"inCall":true,"ready":true,"level":0.65}));
            });
            rt.frame(2.5);
            click(&mut rt,"mode-discord",3.);
            click(&mut rt,"local-microphone",3.5);
            assert!(rt.state.local.selected && rt.state.local.ready && rt.state.dropdown.is_none());
            assert!(call_action(&rt.state)==CallAction::Leave);
        }
    }

    #[test]
    fn call_banner_is_stable_and_setup_focuses_the_target_editor() {
        let mut rt = workspace((1100., 720.));
        let before = rt.presented("voice-join").unwrap().0;
        click(&mut rt, "overview-call", 0.1);
        let after = rt.presented("call-action").unwrap().0;
        assert_eq!(before, after);
        click(&mut rt, "call-action", 0.6);
        assert!(
            rt.state.tab == Tab::Settings
                && rt.state.settings_section == SettingsSection::Connection
        );
        rt.key(KeyEvent {
            key: Key::Text("7".into()),
            mods: Default::default(),
        });
        rt.frame(1.0);
        assert_eq!(rt.state.target_user.text, "7");
        click(&mut rt, "history-back", 1.3);
        assert!(rt.state.tab == Tab::Call && call_action(&rt.state) == CallAction::OpenSettings);
        click(&mut rt, "history-forward", 1.8);
        assert_eq!(rt.state.target_user.text, "7");
        assert!(!rt.state.joined);
    }
    #[test]
    fn repeated_navigation_does_not_duplicate_history_and_new_paths_clear_forward() {
        let mut s = State::default();
        s.brain_ui.dev = true;
        Page(Tab::Overview).visit(&mut s);
        assert!(s.history.back.is_empty());
        Settings(SettingsSection::Runtime).visit(&mut s);
        Page(Tab::Settings).visit(&mut s);
        assert_eq!(s.history.back.len(), 1);
        step(&mut s, false);
        Page(Tab::Models).visit(&mut s);
        assert!(s.history.forward.is_empty());
        for _ in 0..50 {
            Page(Tab::Overview).visit(&mut s);
            Page(Tab::Models).visit(&mut s);
        }
        assert_eq!(s.history.back.len(), 32);
        assert_ne!(
            Page(Tab::Models).glyph().name,
            Tests(TestCenterView::LoadedModels).glyph().name
        );
    }
    #[test]
    fn narrow_rail_shows_labels_and_keeps_navigation_available() {
        let mut rt = workspace((420., 500.));
        rt.update(|_, tx| tx.scroll_into_view("Brain"));
        rt.frame(0.01);
        rt.frame(0.31);
        let [x, y, w, h] = rt.presented("Brain").unwrap().0;
        rt.pointer_move(x + w / 2.0, y + h / 2.0);
        rt.frame(0.41);
        assert!(rt.presented("nav-tip").is_some());
        click(&mut rt, "Brain", 0.5);
        assert!(rt.state.tab == Tab::Brain);
        click(&mut rt, "history-back", 1.1);
        assert!(rt.state.tab == Tab::Overview);
    }
    #[test]
    fn changing_the_pipeline_keeps_the_switch_and_shortcuts_in_place() {
        for size in [(1100., 720.), (1320., 840.)] {
            let mut rt = workspace(size);
            let keys = [
                "duplex",
                "overview-models",
                "overview-voice-test",
                "open-brain",
                "overview-loaded-models",
            ];
            let before = keys.map(|key| rt.presented(key).unwrap().0);
            click(&mut rt, "duplex", 0.15);
            assert!(rt.state.duplex && rt.presented("overview-duplex").is_some());
            for (key, rect) in keys.into_iter().zip(before) {
                let after = rt.presented(key).unwrap().0;
                assert!(
                    (rect[0] - after[0]).abs() < 1.0 && (rect[1] - after[1]).abs() < 1.0,
                    "{key} moved from {rect:?} to {after:?}"
                );
            }
            click(&mut rt, "duplex", 0.7);
            assert!(!rt.state.duplex && rt.presented("overview-stage-1").is_some());
        }
    }

    #[test]
    fn library_and_worker_links_reach_different_places() {
        let mut rt = workspace((1100., 720.));
        click(&mut rt, "overview-models", 0.15);
        assert!(rt.presented("model-library-card").is_some());
        click(&mut rt, "library-loaded-models", 0.6);
        assert!(rt.presented("loaded-models-card").is_some());
        click(&mut rt, "workers-library", 1.1);
        assert!(rt.presented("model-library-card").is_some());
        click(&mut rt, "resident-nav", 1.6);
        assert!(rt.presented("loaded-models-card").is_some());
    }

    #[test]
    fn settings_tabs_stay_in_place_while_the_body_scrolls() {
        let mut rt = workspace((700., 500.));
        click(&mut rt, "Settings", 0.1);
        click(&mut rt, "settings-Runtime", 0.6);
        let tabs = rt.presented("settings-Connection").unwrap().0;
        let y = rt.presented("dialog-backend").unwrap().0[1];
        rt.wheel(370., 350., -120.);
        rt.frame(1.1);
        rt.frame(1.5);
        assert_eq!(tabs, rt.presented("settings-Connection").unwrap().0);
        assert!(
            rt.presented("dialog-backend")
                .is_none_or(|(rect, _)| rect[1] < y - 1.0)
        );
        click(&mut rt, "settings-Connection", 1.8);
        let input = rt.presented("target-user").unwrap().0;
        assert!(input[1] > tabs[1] + tabs[3] && input[1] + input[3] < 500.0);
    }
}
