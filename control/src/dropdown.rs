//! A shared anchored listbox for settings and installed test models.
//! Keep focus on the trigger. Only an explicit choice changes the setting.
use super::*;
use controls::{AUTO, CHECK, CHEVRON, CPU, Finish, GPU};
use rune::{Align, HasPopup, Key, KeyEvent, Side, TextStyle};

const BACKENDS: [(&str, &str, &str); 4] = [
    ("auto", "Auto", "Automatic selection"),
    ("cpu", "CPU", "Processor only"),
    ("cuda", "CUDA", "NVIDIA GPU"),
    ("vulkan", "Vulkan", "Vulkan GPU"),
];
const LAYERS: [u64; 4] = [99, 12, 22, 26];

#[derive(Copy, Clone, PartialEq, Eq)]
pub(super) enum Field {
    Microphone,
    Playback,
    Moderation(moderation::Choice),
    Integration(integrations::Choice),
    Backend,
    Layers,
    Recognition,
    Conversation,
    Voice,
}

pub(super) struct Open {
    field: Field,
    cursor: String,
}

struct Item {
    id: String,
    title: String,
    detail: String,
}

impl Field {
    fn key(self, s: &State) -> String {
        match self {
            Self::Integration(choice) => return choice.key(s),
            Self::Moderation(choice) => choice.key(),
            Self::Backend => "dialog-backend",
            Self::Microphone => "local-microphone",
            Self::Playback => "local-playback",
            Self::Layers => "dialog-gpu-offload",
            Self::Recognition => "test-asr",
            Self::Conversation => "test-dialog",
            Self::Voice => "test-tts",
        }.into()
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Integration(_) => "Discord server",
            Self::Moderation(choice) => choice.label(),
            Self::Backend => "Dialog model backend",
            Self::Microphone => "Microphone",
            Self::Playback => "Playback device",
            Self::Layers => "GPU offload",
            Self::Recognition => "Speech recognition",
            Self::Conversation => "Conversation",
            Self::Voice => "Voice",
        }
    }

    fn caption(self, s: &State) -> &str {
        match self {
            Self::Integration(choice) => choice.label(s),
            _ => self.label(),
        }
    }

    pub(super) fn model_role(self) -> Option<usize> {
        match self {
            Self::Recognition => Some(0),
            Self::Conversation => Some(1),
            Self::Voice => Some(3),
            _ => None,
        }
    }

    pub(super) fn glyph(self, id: &str) -> &'static Icon {
        match self {
            Self::Integration(_) => &navigation::SERVERS,
            Self::Moderation(_) => &moderation::SHIELD,
            Self::Backend if id == "cpu" => &CPU,
            Self::Backend if id == "auto" => &AUTO,
            Self::Backend => &GPU,
            Self::Layers => &ICON_MODELS,
            Self::Recognition | Self::Microphone => &ICON_MIC,
            Self::Conversation => &navigation::MESSAGE,
            Self::Voice | Self::Playback => &ICON_VOICE,
        }
    }

    fn items(self, s: &State) -> Vec<Item> {
        match self {
            Self::Playback => s.local.outputs.iter().map(|(id,title)|Item{id:id.clone(),title:title.clone(),detail:String::new()}).collect(),
            Self::Microphone => s.local.inputs.iter().map(|(id,title)|Item{id:id.clone(),title:title.clone(),detail:String::new()}).collect(),
            Self::Integration(choice) => choice
                .items(s)
                .into_iter()
                .map(|(id, title)| Item {
                    id,
                    title,
                    detail: String::new(),
                })
                .collect(),
            Self::Moderation(choice) => choice
                .items(s)
                .into_iter()
                .map(|(id, title)| Item {
                    id,
                    title,
                    detail: String::new(),
                })
                .collect(),
            Self::Backend => BACKENDS
                .into_iter()
                .map(|(id, title, detail)| Item {
                    id: id.into(),
                    title: title.into(),
                    detail: detail.into(),
                })
                .collect(),
            Self::Layers => LAYERS
                .into_iter()
                .map(|n| Item {
                    id: n.to_string(),
                    title: if n == 99 {
                        "Full".into()
                    } else {
                        format!("{n} layers")
                    },
                    detail: if n == 99 {
                        "All layers".into()
                    } else {
                        "Rest on CPU".into()
                    },
                })
                .collect(),
            _ => s
                .models
                .iter()
                .filter(|m| test_eligible(m, self.model_role().unwrap()))
                .filter(|m| m.role!="dialog" || s.conversation.status["active"].is_null() || m.id=="conversation-api")
                .map(|m| Item {
                    id: m.id.clone(),
                    title: m.label.clone(),
                    detail: if m.loaded {
                        "Loaded"
                    } else if m.active {
                        "Active"
                    } else {
                        ""
                    }
                    .into(),
                })
                .collect(),
        }
    }

    fn selection(self, s: &State) -> String {
        match self {
            Self::Integration(choice) => choice.selection(s),
            Self::Moderation(choice) => choice.selection(s),
            Self::Backend => s.dialog_backend.clone(),
            Self::Playback => s.local.output.clone(),
            Self::Microphone => s.local.device.clone(),
            Self::Layers => s.dialog_gpu_layers.to_string(),
            _ => test_selected(s, self.model_role().unwrap())
                .map(|m| m.id.clone())
                .unwrap_or_default(),
        }
    }

    fn available(self, s: &State) -> bool {
        match self {
            Self::Integration(choice) => !choice.items(s).is_empty(),
            Self::Playback => s.tab==Tab::Call && s.local.selected && !s.joined && !s.local.outputs.is_empty(),
            Self::Microphone => s.tab==Tab::Call && s.local.selected && !s.joined && !s.local.inputs.is_empty(),
            Self::Moderation(choice) => s.tab == Tab::Moderation && !s.integrations.safety && !choice.items(s).is_empty(),
            Self::Backend | Self::Layers => {
                s.tab == Tab::Settings
                    && s.settings_section == SettingsSection::Runtime
                    && (self != Self::Layers || s.dialog_backend != "cpu")
            }
            _ => {
                s.tab == Tab::TestCenter
                    && s.test_center_view == TestCenterView::VoiceTest
                    && s.test_status["running"].as_bool() != Some(true)
            }
        }
    }

    fn item_key(self, s: &State, id: &str) -> String {
        format!("{}-{id}", self.key(s))
    }
}

fn open(s: &mut State, field: Field, tx: &mut Tx, keyboard: bool) {
    if !field.available(s) {
        return;
    }
    let items = field.items(s);
    let Some(first) = items.first() else { return };
    let selected = field.selection(s);
    let cursor = items
        .iter()
        .find(|item| item.id == selected)
        .unwrap_or(first)
        .id
        .clone();
    tx.focus(field.key(s), keyboard);
    tx.scroll_into_view(field.item_key(s, &cursor));
    s.dropdown = Some(Open { field, cursor });
}

fn dismiss(s: &mut State, tx: &mut Tx, keyboard: bool) {
    if let Some(menu) = s.dropdown.take() {
        tx.focus(menu.field.key(s), keyboard);
    }
}

fn choose(s: &mut State, id: &str, tx: &mut Tx, keyboard: bool) {
    let Some(field) = s.dropdown.as_ref().map(|m| m.field) else {
        return;
    };
    dismiss(s, tx, keyboard);
    // A refresh may have removed the option or started a test while the list was open.
    if !field.available(s) || field.selection(s) == id {
        return;
    }
    match field {
        Field::Integration(choice) => choice.choose(s, id),
        Field::Microphone => local_call::select(s,id),
        Field::Playback => local_call::select_output(s,id),
        Field::Moderation(choice) => choice.choose(s, id),
        Field::Backend => {
            if let Some((backend, _, _)) = BACKENDS.into_iter().find(|(name, _, _)| *name == id) {
                if s.brain_ui.dev {
                    s.dialog_backend = backend.into();
                } else {
                    set_dialog_backend(s, backend);
                }
            }
        }
        Field::Layers => {
            if let Some(n) = LAYERS.into_iter().find(|n| n.to_string() == id) {
                if s.brain_ui.dev {
                    s.dialog_gpu_layers = n;
                } else {
                    set_dialog_gpu_layers(s, n);
                }
            }
        }
        _ => {
            let role = field.model_role().unwrap();
            if s.models
                .iter()
                .any(|m| m.id == id && test_eligible(m, role))
            {
                s.test_choices
                    .insert(test_role_key(role).into(), id.to_owned());
            }
        }
    }
}

fn activate(key: &Key) -> bool {
    *key == Key::Enter || matches!(key,Key::Text(t) if t == " ")
}

pub(super) fn keyboard(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(menu) = &s.dropdown else {
        return false;
    };
    if event.key == Key::Tab {
        s.dropdown = None;
        return false;
    }
    if event.key == Key::Escape {
        dismiss(s, tx, true);
        return true;
    }
    if activate(&event.key) {
        let id = menu.cursor.clone();
        choose(s, &id, tx, true);
        return true;
    }
    let field = menu.field;
    let items = field.items(s);
    let len = items.len();
    if len == 0 {
        dismiss(s, tx, true);
        return true;
    }
    let i = items
        .iter()
        .position(|item| item.id == menu.cursor)
        .unwrap_or_default();
    let next = match event.key {
        Key::Up => (i + len - 1) % len,
        Key::Down => (i + 1) % len,
        Key::Home => 0,
        Key::End => len - 1,
        _ => return false,
    };
    let cursor = items[next].id.clone();
    tx.scroll_into_view(field.item_key(s, &cursor));
    s.dropdown = Some(Open { field, cursor });
    true
}

pub(super) fn validate(s: &mut State) {
    if let Some(menu) = &s.dropdown {
        let field = menu.field;
        if !field.available(s)
            || field.model_role().is_some_and(|role| {
                !s.models
                    .iter()
                    .any(|m| m.id == menu.cursor && test_eligible(m, role))
            })
        {
            s.dropdown = None;
        }
    }
}

pub(super) fn select(s: &State, field: Field) -> El {
    let key = field.key(s);
    let id = field.selection(s);
    let items = field.items(s);
    let choose_voice = field == Field::Voice && id.is_empty() && !items.is_empty();
    let current = items.into_iter().find(|item| item.id == id);
    let title = current.map(|i| i.title).unwrap_or_else(|| {
        if field==Field::Playback { "Playback device unavailable".into() } else if field==Field::Microphone {
            "Microphone unavailable".into()
        } else if matches!(field, Field::Integration(_)) {
            if field.available(s) { "Choose an option".into() } else { "No options available".into() }
        } else if choose_voice {
            "Choose a voice".into()
        } else if id.is_empty() {
            "No compatible installed model".into()
        } else {
            id.clone()
        }
    });
    let enabled = (!id.is_empty() || choose_voice || matches!(field, Field::Integration(_))) && field.available(s);
    let menu = s.dropdown.as_ref().filter(|m| m.field == field);
    let color = if enabled { ink() } else { dim() };
    let accent = s.tint.accent();
    let mut trigger = row()
        .key(&key)
        .role("combobox")
        .label(field.caption(s))
        .a11y_value(title.clone())
        .has_popup(HasPopup::Listbox)
        .expanded(menu.is_some())
        .aria_disabled(!enabled)
        .w_full()
        .h(42.0)
        .center_y()
        .gap(10.0)
        .px(12.0)
        .radius(10.0)
        .child(icon(field.glyph(&id), 17.0).color(if menu.is_some() { accent } else { muted() }))
        .child(
            text(title)
                .font(TextStyle::new(13.0, 560.0))
                .color(color)
                .grow(1.0)
                .min_w(0.0)
                .max_lines(1)
                .truncate(),
        )
        .child(el().size(1.0, 16.0).fill(line()))
        .child(
            icon(&CHEVRON, 14.0)
                .color(if menu.is_some() { accent } else { muted() })
                .rotate(if menu.is_some() {
                    std::f32::consts::PI
                } else {
                    0.0
                })
                .rotate_motion(motion::SNAPPY),
        );
    if enabled {
        trigger = controls::button(s, &key, trigger)
            .press_scale(0.992)
            .focusable(true)
            .on_press_tx(move |st: &mut State, tx| open(st, field, tx, false))
            .on_key(move |st: &mut State, ev, tx| {
                if activate(&ev.key) || matches!(ev.key, Key::Down | Key::Up) {
                    if !tx.key_repeat() {
                        open(st, field, tx, true);
                    }
                    true
                } else {
                    false
                }
            });
        if let Some(menu) = menu {
            trigger = trigger
                .controls("choice-list")
                .active_descendant(field.item_key(s, &menu.cursor))
                .border(1.0, accent.alpha(0.76))
                .fill(accent.mix(base(), 0.965));
        }
    } else {
        trigger = trigger.fill(panel()).border(1.0, line());
    }
    col()
        .key(format!("{key}-field"))
        .grow(1.0)
        .min_w(204.0)
        .gap(8.0)
        .child(text(field.caption(s).to_owned()).font(type_::LABEL).color(muted()).w_full().wrap_anywhere())
        .child(trigger)
}

const ROW_H: f32 = 38.0;
const GAP: f32 = 3.0;

pub(super) fn overlay(s: &State, root: El, motion: bool) -> El {
    let Some(menu) = &s.dropdown else { return root };
    let field = menu.field;
    if !field.available(s) {
        return root;
    }
    let items = field.items(s);
    let selected = field.selection(s);
    let width = rune::memo::window_layout(&field.key(s))
        .map_or(292.0, |r| r[2])
        .max(236.0);
    let accent = s.tint.accent();
    let cursor = items
        .iter()
        .position(|it| it.id == menu.cursor)
        .unwrap_or_default();
    let highlight = el()
        .key("choice-highlight")
        .absolute(0.0, 0.0)
        .w_full()
        .h(ROW_H)
        .radius(8.0)
        .fill(accent.alpha(0.105))
        .border(1.0, accent.alpha(0.18))
        .offset(0.0, cursor as f32 * (ROW_H + GAP))
        .offset_motion(Curve::tween(0.145, Easing::EASE_OUT))
        .shader(controls::finish(
            s,
            "choice-highlight",
            Finish::Graphite,
            8.0,
            false,
        ));
    let mut list = col().w_full().gap(GAP).child(highlight);
    for item in items {
        let chosen = selected == item.id;
        let active = menu.cursor == item.id;
        let id = item.id;
        let glyph = field.glyph(&id);
        let hover_id = id.clone();
        let color = if active || chosen { ink() } else { muted() };
        let row = row()
            .key(field.item_key(s, &id))
            .role("option")
            .label(item.title.clone())
            .checked(chosen)
            .h(ROW_H)
            .w_full()
            .radius(8.0)
            .px(10.0)
            .center_y()
            .gap(10.0)
            .cursor(rune::Cursor::Pointer)
            .press_scale(0.985)
            .press(accent.alpha(0.1))
            .on_hover_change(move |st: &mut State, inside, _| {
                if inside
                    && let Some(open) = &mut st.dropdown
                    && open.field == field
                {
                    open.cursor.clone_from(&hover_id);
                }
            })
            .on_press_tx(move |st: &mut State, tx| choose(st, &id, tx, false))
            .child(icon(glyph, 16.0).color(if chosen { accent } else { color }))
            .child(
                text(item.title)
                    .font(type_::LABEL)
                    .color(color)
                    .grow(1.0)
                    .min_w(0.0)
                    .max_lines(1)
                    .truncate(),
            )
            .child(
                text(item.detail)
                    .font(TextStyle::new(11.0, 480.0))
                    .color(dim())
                    .max_lines(1)
                    .truncate(),
            )
            .child(if chosen {
                icon(&CHECK, 15.0).color(accent)
            } else {
                el().size(15.0, 15.0)
            });
        list = list.child(row);
    }
    let backdrop = el()
        .key("choice-dismiss")
        .w_full()
        .h_full()
        .anchored_backdrop(field.key(s))
        .on_press_tx(|st: &mut State, tx| dismiss(st, tx, false))
        .on_escape(|st: &mut State, tx| dismiss(st, tx, true))
        .wheel_dismiss_below(true);
    let popup = col()
        .key("choice-list")
        .label(field.caption(s))
        .role("listbox")
        .anchored_fit(field.key(s), Side::Bottom, Align::Start, 6.0)
        .anchored_round()
        .transition(controls::popover(motion))
        .transition_motion(
            Curve::tween(0.185, Easing::EASE_OUT),
            Curve::tween(0.10, Easing::EASE_IN),
        )
        .w(width)
        .max_h(262.0)
        .min_h(0.0)
        .padding(6.0)
        .radius(13.0)
        .fill(panel())
        .border(1.0, rim())
        .shadow(10.0, 30.0, base().alpha(0.84))
        .child(
            el().key("choice-surface")
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .radius(13.0)
                .fill(card_bottom())
                .border(1.0, rim())
                .shader(controls::finish(
                    s,
                    "choice-surface",
                    Finish::Menu,
                    13.0,
                    motion,
                )),
        )
        .child(
            col()
                .key("choice-scroll")
                .w_full()
                .min_h(0.0)
                .shrink()
                .scroll(rune::ScrollSpec::default())
                .child(list),
        );
    root.child(backdrop).child(popup)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::Runtime;

    fn start(mut state: State, size: (f32, f32)) -> Runtime<State> {
        state.brain_ui.dev = true;
        let mut rt = Runtime::new(state, view, size, rune::Env::new(true, 1.0));
        rt.frame(0.0);
        rt
    }

    fn settings() -> State {
        State {
            tab: Tab::Settings,
            settings_section: SettingsSection::Runtime,
            ..Default::default()
        }
    }

    fn click(rt: &mut Runtime<State>, key: &str, t: f64) {
        let [x, y, w, h] = rt
            .presented(key)
            .unwrap_or_else(|| panic!("missing {key}"))
            .0;
        rt.pointer_move(x + w * 0.5, y + h * 0.5);
        rt.pointer_down(x + w * 0.5, y + h * 0.5);
        rt.pointer_up(x + w * 0.5, y + h * 0.5);
        rt.frame(t);
        rt.frame(t + 0.3);
    }

    fn key(rt: &mut Runtime<State>, key: Key, t: f64) {
        rt.key(KeyEvent {
            key,
            mods: Default::default(),
        });
        rt.frame(t);
        rt.frame(t + 0.3);
    }

    #[test]
    fn menu_previews_without_saving_and_restores_keyboard_focus() {
        let mut rt = start(settings(), (1100.0, 720.0));
        click(&mut rt, "dialog-backend", 0.1);
        let [x, y, w, h] = rt.presented("dialog-backend-cuda").unwrap().0;
        rt.pointer_move(x + w * 0.5, y + h * 0.5);
        rt.frame(0.5);
        assert_eq!(rt.state.dropdown.as_ref().unwrap().cursor, "cuda");
        assert_eq!(rt.state.dialog_backend, "auto");
        key(&mut rt, Key::Escape, 0.6);
        assert!(rt.state.dropdown.is_none());
        assert_eq!(rt.state.dialog_backend, "auto");
        key(&mut rt, Key::Down, 1.1);
        assert!(rt.state.dropdown.is_some());
        key(&mut rt, Key::End, 1.55);
        assert_eq!(rt.state.dropdown.as_ref().unwrap().cursor, "vulkan");
        key(&mut rt, Key::Up, 2.0);
        key(&mut rt, Key::Enter, 2.45);
        assert!(rt.state.dropdown.is_none());
        assert_eq!(rt.state.dialog_backend, "cuda");
        key(&mut rt, Key::Enter, 2.9);
        key(&mut rt, Key::Tab, 3.35);
        assert!(rt.state.dropdown.is_none());
    }

    #[test]
    fn cpu_choice_hides_offload_and_keeps_the_layer_setting() {
        let mut rt = start(settings(), (1100.0, 720.0));
        click(&mut rt, "dialog-gpu-offload", 0.1);
        click(&mut rt, "dialog-gpu-offload-22", 0.6);
        assert_eq!(rt.state.dialog_gpu_layers, 22);
        click(&mut rt, "dialog-backend", 1.1);
        click(&mut rt, "dialog-backend-cpu", 1.6);
        assert_eq!(rt.state.dialog_backend, "cpu");
        assert!(rt.presented("dialog-gpu-offload").is_none());
        click(&mut rt, "dialog-backend", 2.1);
        click(&mut rt, "dialog-backend-auto", 2.6);
        assert!(rt.presented("dialog-gpu-offload").is_some());
        assert_eq!(rt.state.dialog_gpu_layers, 22);
    }

    #[test]
    fn menus_fit_small_windows_and_dismiss_without_activating_controls_below() {
        for size in [(420.0, 400.0), (710.0, 540.0), (1100.0, 720.0)] {
            let mut s = settings();
            s.animations = false;
            let mut rt = start(s, size);
            click(&mut rt, "dialog-backend", 0.1);
            let [x, y, w, h] = rt.presented("choice-list").unwrap().0;
            assert!(
                x >= 0.0 && y >= 0.0 && x + w <= size.0 + 1.0 && y + h <= size.1 + 1.0 && h >= 38.0,
                "{x} {y} {w} {h}"
            );
            rt.pointer_down(18.0, 100.0);
            rt.pointer_up(18.0, 100.0);
            rt.frame(0.7);
            assert!(rt.state.dropdown.is_none());
            assert!(rt.state.tab == Tab::Settings);
            assert_eq!(rt.state.dialog_backend, "auto");
        }
    }

    #[test]
    fn installed_model_list_scrolls_and_invalidates_on_runtime_changes() {
        let mut s = State::default();
        seed_test_center(&mut s);
        for i in 3..24 {
            s.models.push(ModelRow {
                id: format!("model-{i}"),
                label: format!("Model {i}"),
                role: "dialog".into(),
                component: true,
                installed: true,
                support: "supported".into(),
                ..Default::default()
            });
        }
        let mut rt = start(s, (1040.0, 750.0));
        click(&mut rt, "test-dialog", 0.1);
        key(&mut rt, Key::End, 0.6);
        let [_, y, _, h] = rt.presented("choice-list").unwrap().0;
        let [_, row_y, _, row_h] = rt.presented("test-dialog-model-23").unwrap().0;
        assert!(
            row_y >= y && row_y + row_h <= y + h + 1.0,
            "last option outside viewport: {row_y}, {y}, {h}"
        );
        key(&mut rt, Key::Enter, 1.1);
        assert_eq!(rt.state.test_choices["dialog"], "model-23");
        click(&mut rt, "test-dialog", 1.6);
        rt.update(|st, _| {
            st.models.last_mut().unwrap().runtime_ready = Some(false);
            validate(st);
        });
        rt.frame(2.1);
        assert!(rt.state.dropdown.is_none());
        assert_eq!(Field::Conversation.selection(&rt.state), "demo-dialog-0");
        rt.update(|st, _| st.test_status["running"] = true.into());
        rt.frame(2.6);
        click(&mut rt, "test-dialog", 3.1);
        assert!(rt.state.dropdown.is_none());
    }
}
