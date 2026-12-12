//! Discord's permission report is advisory. Check the actual target for moves,
//! keep each server's draft intact and never send the report back as settings.
use super::*;
use rune::{Key, TextStyle};

const ENTRY: &str = "moderation-permissions";
const SCROLL: &str = "permissions-scroll";
const SAVE: &str = "moderation-save";

pub(super) struct Popup {
    trigger: &'static str,
    selection: Option<Choice>,
    request: Option<Value>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Status {
    Available,
    Limited,
    Unknown,
    Missing,
}

impl Status {
    fn read(value: &Value) -> Self {
        match value["status"].as_str() {
            Some("ok") => Self::Available,
            Some("limited") => Self::Limited,
            Some("missing") => Self::Missing,
            _ => Self::Unknown,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Available => "Available",
            Self::Missing => "Missing",
            Self::Limited => "Limited",
            Self::Unknown => "Unknown",
        }
    }

    fn color(self) -> rune::Color {
        match self {
            Self::Available => oklch(0.82, 0.12, 157.0),
            Self::Limited => oklch(0.84, 0.12, 81.0),
            Self::Missing => oklch(0.79, 0.135, 23.0),
            Self::Unknown => muted(),
        }
    }
}

fn actions() -> impl Iterator<Item = (&'static str, &'static str)> {
    VOICE
        .into_iter()
        .chain(SERIOUS)
        .chain([("points", "Points")])
}

// For old bridges, give useful guidance without inferring any permission.
fn requirement(action: &str) -> &'static str {
    match action {
        "move" => "Move Members · View Channel · Connect",
        "disconnect" => "Move Members",
        "mute" => "Mute Members",
        "deafen" => "Deafen Members",
        "warn" => "View Channel · Send Messages",
        "timeout" => "Timeout Members",
        "kick" => "Kick Members",
        "ban" => "Ban Members",
        "points" => "Local count · each step needs its own permissions",
        "roles" => "Kiku’s role must outrank the member for role-based actions.",
        _ => "Refresh to check permissions.",
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Target<'a> {
    action: &'a str,
    channel: &'a str,
}

impl<'a> Target<'a> {
    fn new(action: &'a str, channel: &'a str) -> Self {
        Self {
            action,
            channel: if action == "move" { channel } else { "" },
        }
    }

    fn check(self, server: &Server) -> &Value {
        if self.channel.is_empty() {
            return &server.permissions["actions"][self.action];
        }
        server.permissions["channels"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|c| c["id"].as_str() == Some(self.channel))
            .unwrap_or(&Value::Null)
    }

    fn label(self, server: &Server) -> String {
        if !self.channel.is_empty() {
            let name = channel_name(server, self.channel).unwrap_or("Unavailable channel");
            return format!("Move to {name}");
        }
        actions()
            .find(|(id, _)| *id == self.action)
            .map_or("Action", |(_, label)| label)
            .into()
    }
}

fn channel_name<'a>(server: &'a Server, id: &str) -> Option<&'a str> {
    server
        .channels
        .iter()
        .find(|(key, _)| key == id)
        .map(|(_, label)| label.as_str())
}

// An explicit selection previews that action even on a disabled rule. A live
// save or a preview-to-live switch checks only actions that could actually run.
fn targets(draft: &Draft, selection: Option<Choice>) -> Vec<Target<'_>> {
    let mut list = Vec::new();
    let mut add = |target| {
        if !list.contains(&target) {
            list.push(target);
        }
    };
    match selection {
        Some(Choice::StepAction(i) | Choice::StepChannel(i)) => {
            if let Some(step) = draft.steps.get(i) {
                add(Target::new(&step.action, &step.channel));
            }
        }
        _ => {
            for (index, rule) in draft.rules.iter().enumerate() {
                let include = match selection {
                    Some(Choice::Action(kind) | Choice::Channel(kind)) => index == kind as usize,
                    _ => rule.enabled,
                };
                if include {
                    add(Target::new(&rule.action, &rule.channel));
                    if rule.action == "points" {
                        for step in draft.steps.iter().filter(|s| s.enabled) {
                            add(Target::new(&step.action, &step.channel));
                        }
                    }
                }
            }
        }
    }
    list
}

fn needs_review(server: &Server, selection: Option<Choice>) -> bool {
    targets(&server.draft, selection)
        .iter()
        .any(|t| Status::read(t.check(server)) != Status::Available)
}

pub(super) fn review(panel: &mut Moderation, trigger: &'static str, selection: Option<Choice>) {
    // A cached green status may change while Discord is answering.
    if panel.check.is_some()
        || panel
            .current()
            .is_some_and(|server| needs_review(server, selection))
    {
        panel.popup = Some(Popup {
            trigger,
            selection,
            request: None,
        });
    }
}

pub(super) fn review_save(panel: &mut Moderation) -> bool {
    let Some(server) = panel.current() else {
        return false;
    };
    if server.draft.preview
        || (panel.check.is_none() && !needs_review(server, None))
        || targets(&server.draft, None).is_empty()
    {
        return false;
    }
    // Let ordinary validation show missing phrases, channels etc. first.
    let Ok(body) = server.payload() else {
        return false;
    };
    panel.pending = None;
    panel.popup = Some(Popup {
        trigger: SAVE,
        selection: None,
        request: Some(body),
    });
    true
}

pub(super) fn open(st: &mut State) {
    permission_refresh::request(st);
    show_for_server(st, ENTRY);
}

pub(super) fn show_for_server(st: &mut State, trigger: &'static str) {
    st.moderation.pending = None;
    st.moderation.popup = Some(Popup {
        trigger,
        selection: None,
        request: None,
    });
}

fn close(st: &mut State) {
    st.moderation.popup = None;
}

pub(super) fn cancel_save(panel: &mut Moderation) {
    if panel.popup.as_ref().is_some_and(|p| p.request.is_some()) {
        panel.popup = None;
        panel.notice = "Check your move destination and save the rules again.".into();
    }
}

fn continue_save(st: &mut State, tx: &mut Tx) {
    if st.moderation.check.is_some() {
        return;
    }
    let Some(previous) = st.moderation.popup.take().and_then(|p| p.request) else {
        return;
    };
    if st
        .moderation
        .current()
        .and_then(|server| server.payload().ok())
        .as_ref()
        != Some(&previous)
    {
        return;
    }
    // Acknowledging a permission warning never authorizes kicks or bans.
    save_after_review(st, false);
    if matches!(st.moderation.pending, Some(Confirmation::Save(_))) {
        tx.scroll_into_view("confirm-live");
        tx.focus("cancel-live", true);
    }
}

pub(super) fn entry(s: &State, server: &Server) -> El {
    let active = targets(&server.draft, None);
    let status = active.iter().map(|t| Status::read(t.check(server))).max();
    let mut button = row()
        .h(34.0)
        .px(11.0)
        .radius(8.0)
        .center()
        .gap(7.0)
        .role("button")
        .label("Check permissions")
        .focusable(true)
        .press_on_return()
        .on_press(open)
        .child(icon(&SHIELD, 15.0).color(status.map_or_else(muted, Status::color)))
        .child(text("Check permissions").font(type_::LABEL).color(ink()));
    if let Some(status) = status {
        let label = if s.moderation.check.is_some() {
            "Rules · Checking".into()
        } else {
            format!("Rules · {}", status.label())
        };
        button = button
            .label(format!("Check permissions · {label}"))
            .child(text(label).font(type_::LABEL).color(status.color()));
    }
    controls::button(s, ENTRY, button)
}

fn note(message: impl Into<String>) -> El {
    text(message.into())
        .w_full()
        .wrap_anywhere()
        .font(type_::LABEL)
        .color(muted())
}

fn section(title: &'static str) -> El {
    text(title).font(TextStyle::new(11.0, 660.0)).color(dim())
}

fn check_row(action: &str, title: String, check: &Value, compact: bool) -> El {
    let status = Status::read(check);
    let color = status.color();
    let badge = el()
        .center()
        .radius(7.0)
        .h(23.0)
        .w(84.0)
        .fill(color.alpha(0.09))
        .child(
            text(status.label())
                .color(color)
                .font(TextStyle::new(12.0, 600.0)),
        );
    let label = text(title)
        .font(TextStyle::new(13.0, 600.0))
        .color(ink())
        .wrap_anywhere();
    let required = check["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(" · ");
    let mut details = col()
        .min_w(0.0)
        .gap(3.0)
        .child(note(if required.is_empty() {
            requirement(action).to_owned()
        } else {
            required
        }));
    let detail = check["detail"].as_str().unwrap_or("").trim();
    // The badge already conveys successful access. Reserve the second line for
    // exceptions and for actions that still have speaker-specific limitations.
    if !detail.is_empty()
        && (status != Status::Available || matches!(action, "move" | "points" | "roles" | "warn"))
    {
        details = details.child(note(detail));
    } else if status == Status::Unknown {
        details = details.child(note("Refresh to check Discord access."));
    }
    if compact {
        col()
            .w_full()
            .gap(4.0)
            .child(
                row()
                    .w_full()
                    .center_y()
                    .gap(8.0)
                    .child(label.grow(1.0).min_w(0.0))
                    .child(badge),
            )
            .child(details.w_full())
    } else {
        row()
            .w_full()
            .gap(12.0)
            .child(label.w(148.0))
            .child(details.grow(1.0))
            .child(badge)
    }
}

fn report(server: &Server, popup: &Popup, compact: bool, checking: bool) -> El {
    let mut focus = targets(&server.draft, popup.selection);
    focus.sort_by_key(|t| std::cmp::Reverse(Status::read(t.check(server))));
    let source = server.permissions["sourceChannelId"].as_str().unwrap_or("");
    let context = match channel_name(server, source) {
        Some(name) => format!("Voice source · {name}"),
        None if source.is_empty() => {
            "Voice access can vary by channel. Starting a new call also requires Speak.".into()
        }
        None => "The current voice channel is unavailable.".into(),
    };
    let mut body = col().w_full().pr(10.0).gap(10.0);
    if popup.request.is_some() {
        let warning = if checking {
            "Checking the latest permissions. Your draft is unchanged."
        } else if needs_review(server, None) {
            "Some live actions may fail. Go back to edit the rules or enable Preview only. Saving does not grant permissions."
        } else {
            "Bot permissions verified. Continue to save these live rules."
        };
        body = body.child(note(warning).color(ink()));
    } else if popup.trigger != ENTRY && popup.trigger != Choice::Server.key() {
        body = body.child(
            note(if server.draft.preview {
                "Your selection is kept. Preview only leaves Discord unchanged."
            } else {
                "Your selection is kept. Check these permissions before enabling live actions."
            })
            .color(ink()),
        );
    }
    body = body.child(note(context));
    if !focus.is_empty() {
        body = body.child(section(if popup.selection.is_some() {
            "YOUR SELECTION"
        } else {
            "ENABLED RULES"
        }));
        for &target in &focus {
            body = body.child(check_row(
                target.action,
                target.label(server),
                target.check(server),
                compact,
            ));
        }
    }
    let mut other = actions()
        .filter(|(id, _)| !focus.iter().any(|t| t.action == *id))
        .peekable();
    if other.peek().is_some() {
        body = body
            .child(el().w_full().h(1.0).fill(line()))
            .child(section(if focus.is_empty() {
                "ALL ACTIONS"
            } else {
                "OTHER ACTIONS"
            }));
    }
    for (id, label) in other {
        body = body.child(
            check_row(
                id,
                label.into(),
                &server.permissions["actions"][id],
                compact,
            )
            .key(format!("permissions-action-{id}")),
        );
    }
    body = body
        .child(el().w_full().h(1.0).fill(line()))
        .child(check_row(
            "roles",
            "Role hierarchy".into(),
            &server.permissions["roles"],
            compact,
        ))
        .child(note(
            "Kiku checks the speaker, their roles and channel access again before acting.",
        ));
    let mut heading = true;
    for (id, name) in &server.channels {
        let target = Target::new("move", id);
        if focus.contains(&target) {
            continue;
        }
        if heading {
            body = body.child(section("MOVE DESTINATIONS"));
            heading = false;
        }
        body = body.child(check_row(
            "move",
            name.to_owned(),
            target.check(server),
            compact,
        ));
    }
    body
}

fn footer(s: &State, server: &Server, popup: &Popup) -> El {
    let back = if popup.trigger == ENTRY || popup.trigger == Choice::Server.key() {
        "Done"
    } else {
        "Back to rules"
    };
    let mut buttons = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .child(
            button(
                s,
                "permissions-refresh",
                "Refresh",
                permission_refresh::request,
            )
            .press_on_return(),
        )
        .child(el().grow(1.0))
        .child(
            button(s, "permissions-close", back, close)
                .autofocus()
                .press_on_return(),
        );
    if popup.request.is_some() {
        let label = if s.moderation.check.is_some() {
            "Checking…"
        } else if needs_review(server, None) {
            "Save anyway"
        } else {
            "Save rules"
        };
        buttons = buttons.child(controls::button(
            s,
            "permissions-continue",
            row()
                .h(34.0)
                .px(12.0)
                .radius(8.0)
                .center()
                .role("button")
                .label(label)
                .disabled(s.moderation.check.is_some())
                .focusable(s.moderation.check.is_none())
                .press_on_return()
                .on_press_tx(continue_save)
                .child(text(label).font(type_::LABEL).color(ink())),
        ));
    }
    buttons
}

pub(super) fn overlay(s: &State, root: El, width: f32, height: f32) -> El {
    let server = s.moderation.current().unwrap();
    let popup = s.moderation.popup.as_ref().unwrap();
    let compact = width < 670.0;
    let margin = if compact || height < 630.0 {
        12.0
    } else {
        24.0
    };
    let top = if width < 680.0 { 32.0 } else { 58.0 };
    let header = row()
        .w_full()
        .center_y()
        .gap(12.0)
        .child(
            el().size(40.0, 40.0)
                .center()
                .radius(11.0)
                .fill(s.tint.accent().alpha(0.09))
                .border(1.0, s.tint.accent().alpha(0.18))
                .child(icon(&SHIELD, 23.0).color(s.tint.accent())),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    text(if s.moderation.check.is_some() {
                        "Checking permissions…"
                    } else {
                        "Discord permissions"
                    })
                    .font(TextStyle::new(18.0, 640.0))
                    .color(ink()),
                )
                .child(note(&server.name).max_lines(2)),
        );
    let dialog = card_frame(s, "discord-permissions")
        .key("permissions-dialog")
        .role("dialog")
        .label(format!("Discord permissions for {}", server.name))
        .modal(false, close)
        .focus_return(popup.trigger)
        .on_key_preview(|_: &mut State, event, tx| {
            match event.key {
                Key::PageDown => tx.scroll_page(SCROLL, 1),
                Key::PageUp => tx.scroll_page(SCROLL, -1),
                Key::End => tx.scroll_to_bottom(SCROLL),
                Key::Home => tx.scroll_to_y(SCROLL, 0.0),
                _ => return false,
            }
            true
        })
        .w((width - 2.0 * margin).min(740.0))
        .max_h((height - top - 2.0 * margin).clamp(0.0, 860.0))
        .min_h(0.0)
        .padding(if compact { 16.0 } else { 22.0 })
        .gap(14.0)
        .child(header)
        .child(
            col()
                .key(SCROLL)
                .w_full()
                .min_h(0.0)
                .shrink()
                .scroll(rune::ScrollSpec::default())
                .child(report(server, popup, compact, s.moderation.check.is_some())),
        )
        .child(el().w_full().h(1.0).fill(line()))
        .child(footer(s, server, popup));
    root.child(
        col()
            .key("permissions-overlay")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .fill(base().alpha(0.80))
            .child(el().w_full().h(top).window_drag())
            .child(el().grow(1.0).min_h(0.0).w_full().center().child(dialog)),
    )
}

pub(super) fn fixture(restricted: bool) -> Value {
    let mut report = json!({
        "sourceChannelId":"",
        "roles":{"status":"ok","required":["Higher bot role"],"detail":"Only lower roles qualify. Kiku protects owners, staff, bots and operators."},
        "channels":[
            {"id":"lounge","status":"ok","required":["Move Members", "View Channel", "Connect"]},
            {"id":"quiet","status":"ok","required":["Move Members", "View Channel", "Connect"]}
        ]
    });
    for (id, _) in actions() {
        report["actions"][id] = json!({"status":"ok","required":[requirement(id)]});
    }
    if restricted {
        report["sourceChannelId"] = "lounge".into();
        for (id, _) in actions() {
            let mut required = vec!["View Channel", "Connect"];
            if id != "points" {
                required.push(match id {
                    "move" => "Move Members",
                    "warn" => "Send Messages",
                    _ => requirement(id),
                });
            }
            let (status, detail) = match id {
                "move" => ("missing", "Missing Connect in the destination."),
                "mute" => (
                    "missing",
                    "Missing Mute Members in the current voice channel.",
                ),
                "ban" => ("missing", "Missing Ban Members on this server."),
                "points" => (
                    "ok",
                    "Point counting is local. Check each enabled step separately.",
                ),
                "warn" => (
                    "ok",
                    "Kiku can mention the speaker. Notifications depend on their Discord settings.",
                ),
                _ => (
                    "ok",
                    "Bot permissions verified in the current voice channel.",
                ),
            };
            report["actions"][id] = json!({"status":status,"required":required,"detail":detail});
        }
        report["channels"][0] = json!({"id":"lounge","status":"limited","required":["View Channel","Connect","Move Members"],
            "detail":"The destination must differ from the current channel."});
        report["channels"][1] = report["actions"]["move"].clone();
        report["channels"][1]["id"] = "quiet".into();
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{KeyEvent, Runtime};

    fn demo() -> State {
        let mut st = State::default();
        seed(&mut st);
        st.animations = false;
        st
    }

    fn run(st: State, size: (f32, f32)) -> Runtime<State> {
        let mut rt = Runtime::new(st, view, size, rune::Env::new(true, 1.0));
        rt.frame(0.0);
        rt
    }

    fn key(rt: &mut Runtime<State>, key: Key, t: f64) {
        rt.key(KeyEvent {
            key,
            mods: Default::default(),
        });
        rt.frame(t);
        rt.frame(t + 0.1);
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
        rt.frame(t + 0.1);
    }

    #[test]
    fn only_enabled_actions_and_their_actual_destinations_matter_for_live_rules() {
        let mut st = demo();
        let m = &mut st.moderation;
        let server = &mut m.servers[0];
        server.draft.preview = false;
        server.permissions["actions"]["move"]["status"] = "limited".into();
        server.permissions["actions"]["ban"]["status"] = "missing".into();
        server.permissions["channels"][0]["status"] = "missing".into();
        server.permissions["actions"]["timeout"]["status"] = "unknown".into();
        server.draft.steps[1].enabled = false;
        assert!(!review_save(m));
        let mut rt = run(st, (1180.0, 900.0));
        assert!(
            rt.accessibility_json()
                .to_string()
                .contains("Rules · Available")
        );
        let st = &mut rt.state;
        Choice::Channel(Kind::Funny).choose(st, "lounge");
        assert!(permissions_open(st));
        close(st);
        assert!(review_save(&mut st.moderation));
        assert!(st.moderation.popup.as_ref().unwrap().request.is_some());
        st.moderation.edit().rules[0].enabled = false;
        assert!(!permissions_open(st) && !review_save(&mut st.moderation));
        st.moderation.edit().steps[1].enabled = true;
        assert!(review_save(&mut st.moderation));
        st.moderation.edit().rules[1].enabled = false;
        assert!(!review_save(&mut st.moderation));
        st.moderation.servers[0].permissions = Value::Null;
        assert!(!review_save(&mut st.moderation));
    }

    #[test]
    fn old_or_failed_reports_are_unknown_and_preview_can_always_save() {
        let mut st = demo();
        st.moderation.servers[0].permissions = Value::Null;
        Choice::StepAction(0).choose(&mut st, "kick");
        assert!(permissions_open(&st));
        assert!(st.moderation.popup.as_ref().unwrap().request.is_none());
        close(&mut st);
        save(&mut st, false);
        assert!(st.moderation.notice.starts_with("Demo only"));
        st.moderation.edit().preview = false;
        assert!(review_save(&mut st.moderation));
        let mut rt = run(st, (1100.0, 900.0));
        let tree = rt.accessibility_json().to_string();
        for expected in [
            "Unknown",
            "Kick Members",
            "Refresh to check Discord access.",
            "Save anyway",
        ] {
            assert!(tree.contains(expected), "missing {expected}");
        }
        click(&mut rt, "permissions-continue", 0.2);
        assert!(rt.presented("confirm-live").is_some());
        assert!(matches!(
            rt.state.moderation.pending,
            Some(Confirmation::Save(_))
        ));
        assert_eq!(rt.presented_focus_key(), Some("cancel-live"));
        click(&mut rt, "cancel-live", 0.5);
        click(&mut rt, SAVE, 0.8);
        assert!(rt.presented("permissions-continue").is_some());
    }

    #[test]
    fn manual_report_works_without_active_rules_and_restores_focus() {
        let mut st = demo();
        let server = &mut st.moderation.servers[0];
        server.draft.rules[0].enabled = false;
        server.draft.rules[1].enabled = false;
        server.permissions = fixture(true);
        let mut rt = run(st, (1100., 900.));
        assert!(
            !rt.accessibility_json()
                .to_string()
                .contains("Rules · Missing")
        );
        click(&mut rt, ENTRY, 0.1);
        assert!(permissions_open(&rt.state));
        assert!(rt.presented("permissions-continue").is_none());
        for (id, _) in actions() {
            assert!(rt.presented(&format!("permissions-action-{id}")).is_some());
        }
        click(&mut rt, "permissions-close", 0.4);
        assert!(!permissions_open(&rt.state));
        assert_eq!(rt.presented_focus_key(), Some(ENTRY));
        assert!(!rt.state.moderation.current().unwrap().draft.dirty);
    }

    #[test]
    fn selection_and_activation_explain_limits_and_do_not_lose_edits() {
        let mut st = demo();
        st.moderation.servers[0].permissions = fixture(true);
        let mut rt = run(st, (1200.0, 1300.0));
        click(&mut rt, "serious-action", 0.2);
        click(&mut rt, "serious-action-ban", 0.5);
        assert!(permissions_open(&rt.state));
        assert!(rt.presented("permissions-continue").is_none());
        key(&mut rt, Key::Escape, 0.8);
        assert!(!permissions_open(&rt.state));
        assert_eq!(rt.presented_focus_key(), Some("serious-action"));
        assert_eq!(Choice::Action(Kind::Serious).selection(&rt.state), "ban");
        click(&mut rt, "serious-enabled", 1.1);
        assert!(!permissions_open(&rt.state));
        click(&mut rt, "serious-enabled", 1.4);
        assert!(permissions_open(&rt.state));
        click(&mut rt, "permissions-close", 1.7);
        click(&mut rt, "moderation-preview", 2.0);
        assert!(permissions_open(&rt.state));
        click(&mut rt, "permissions-refresh", 2.3);
        assert!(permissions_open(&rt.state));
        click(&mut rt, "permissions-close", 2.6);
        let draft = &rt.state.moderation.current().unwrap().draft;
        assert!(draft.dirty && draft.rules[1].enabled && !draft.preview);
        assert_eq!(draft.rules[1].action, "ban");
    }

    #[test]
    fn switching_servers_replaces_the_report_without_carrying_over_any_save_request() {
        let mut st = demo();
        let servers = json!({"servers":[
            {"id":"demo","name":"First server","permissions":fixture(true)},
            {"id":"second","name":"Second server","permissions":fixture(false)}
        ]});
        st.moderation.update(&servers, None);
        st.moderation.edit().cooldown = 120;
        let mut rt = run(st, (1180., 900.));
        click(&mut rt, Choice::Server.key(), 0.1);
        click(&mut rt, &format!("{}-second", Choice::Server.key()), 0.4);
        assert!(permissions_open(&rt.state));
        assert!(
            rt.accessibility_json()
                .to_string()
                .contains("Discord permissions for Second server")
        );
        assert!(rt.presented("permissions-continue").is_none());
        key(&mut rt, Key::Escape, 0.7);
        assert_eq!(rt.presented_focus_key(), Some(Choice::Server.key()));
        assert_eq!(rt.state.moderation.servers[0].draft.cooldown, 120);
        assert_eq!(rt.state.moderation.selected, 1);
    }

    #[test]
    fn permissions_do_not_follow_history_server_changes_or_revised_drafts() {
        let mut st = demo();
        st.moderation.servers[0].permissions = fixture(true);
        st.moderation.edit().preview = false;
        assert!(review_save(&mut st.moderation));
        st.integrations.safety = true;
        assert!(!permissions_open(&st));
        integrations::show_moderation(&mut st, false);
        assert!(!permissions_open(&st));
        let other = json!({"id":"other","name":"Other"});
        let first = json!({"id":"demo","name":"Demo server","permissions":fixture(true),
            "voiceChannels":[{"id":"quiet","name":"Quiet room"}]});
        st.moderation
            .update(&json!({"servers":[other,first]}), None);
        assert!(review_save(&mut st.moderation));
        Choice::Server.choose(&mut st, "other");
        assert!(permissions_open(&st));
        assert!(st.moderation.popup.as_ref().unwrap().request.is_none());
        Choice::Server.choose(&mut st, "demo");
        assert!(st.moderation.popup.as_ref().unwrap().request.is_none());
        close(&mut st);
        assert!(review_save(&mut st.moderation));
        let mut rt = run(st, (1100., 900.));
        rt.update(|st, _| st.moderation.servers[1].draft.cooldown = 30);
        click(&mut rt, "permissions-continue", 0.1);
        assert!(!permissions_open(&rt.state));
        assert!(rt.state.moderation.notice.is_empty());
        assert!(rt.state.moderation.pending.is_none());
    }

    #[test]
    fn dialog_scrolls_at_small_sizes_and_traps_focus_until_escape() {
        for size in [(420.0, 480.0), (710.0, 540.0), (1360.0, 1030.0)] {
            let mut st = demo();
            seed_permissions(&mut st);
            st.moderation.edit().preview = false;
            assert!(review_save(&mut st.moderation));
            let mut rt = run(st, size);
            let tree = rt.accessibility_json().to_string();
            for expected in [
                "Demo server",
                "Move to Quiet room",
                "Lounge",
                "Role hierarchy",
                "Limited",
                "Missing",
                "Available",
                "Mute Members",
                "Missing Connect in the destination.",
            ] {
                assert!(tree.contains(expected), "missing {expected}");
            }
            for k in [
                "permissions-dialog",
                SCROLL,
                "permissions-close",
                "permissions-refresh",
                "permissions-continue",
            ] {
                let [x, y, w, h] = rt.presented(k).unwrap().0;
                assert!(
                    x > 0. && y > 0. && w > 0. && h > 0. && x + w <= size.0 && y + h <= size.1,
                    "{k} at {x},{y} {w}×{h} on {size:?}"
                );
            }
            click(&mut rt, "Call", 0.2);
            assert!(permissions_open(&rt.state));
            for i in 0..5 {
                key(&mut rt, Key::Tab, 0.5 + i as f64 * 0.3);
                assert!(
                    rt.presented_focus_key()
                        .is_some_and(|k| k.starts_with("permissions-"))
                );
            }
            key(&mut rt, Key::End, 2.1);
            assert_eq!(rt.scroll_at_bottom(SCROLL), Some(true));
            key(&mut rt, Key::Escape, 2.4);
            assert!(!permissions_open(&rt.state));
            assert!(rt.state.moderation.current().unwrap().draft.dirty);
        }
    }
}
