//! Discord first-run setup and the persistent Connection controls. Only the
//! temporary, secure input holds a token. Never display a saved credential.
use super::*;
use rune::{Key, TextStyle};

const TOKEN: &str = "discord-token";
const SERVER: &str = "discord-guild-id";
const PORTAL: &str = "https://discord.com/developers/applications";

static LINK: Icon = Icon {
    name: "discord-connect",
    view: 24.0,
    body: r#"<path d="M9 14.5a5 5 0 0 0 7.3.2l3.2-3.2a5 5 0 0 0-7-7L10.7 6.3M15 9.5a5 5 0 0 0-7.3-.2l-3.2 3.2a5 5 0 0 0 7 7l1.8-1.8" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#,
};
static EXTERNAL: Icon = Icon {
    name: "external-link",
    view: 16.0,
    body: r#"<path d="M8.5 2.5h5v5M7 9l6.5-6.5M6 3H4a1.5 1.5 0 0 0-1.5 1.5v7A1.5 1.5 0 0 0 4 13h7a1.5 1.5 0 0 0 1.5-1.5V10" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round" stroke-linecap="round"/>"#,
};
static CLEAR: Icon = Icon {
    name: "clear-discord-token",
    view: 16.0,
    body: r#"<path d="m4 4 8 8m0-8-8 8" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#,
};

fn help(value: impl Into<String>) -> El {
    text(value.into())
        .w_full()
        .wrap_anywhere()
        .font(type_::LABEL)
        .color(muted())
}

pub(super) fn action(
    s: &State,
    key: &'static str,
    label: &'static str,
    enabled: bool,
    primary: bool,
    press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let fg = if !enabled {
        dim()
    } else if primary {
        base()
    } else {
        ink()
    };
    let button = row()
        .key(key)
        .label(label)
        .role("button")
        .disabled(!enabled)
        .h(36.0)
        .center()
        .px(14.0)
        .radius(9.0)
        .child(text(label).font(TextStyle::new(13.0, 590.0)).color(fg));
    if !enabled {
        return button.fill(raised()).border(1.0, line());
    }
    let button = button.focusable(true).press_on_return().on_press_tx(press);
    if primary {
        accent_button(s, button, false, key)
    } else {
        controls::button(s, key, button)
    }
}

fn title(s: &State, compact: bool) -> El {
    let title = if s.discord.has_token {
        "Discord setup"
    } else {
        "Connect Discord"
    };
    let side = if compact { 34.0 } else { 42.0 };
    row()
        .w_full()
        .center_y()
        .gap(12.0)
        .child(
            el().size(side, side)
                .center()
                .radius(11.0)
                .fill(s.tint.accent().alpha(0.09))
                .border(1.0, s.tint.accent().alpha(0.18))
                .child(icon(&LINK, 23.0).color(s.tint.accent())),
        )
        .child(
            text(title)
                .font(TextStyle::new(if compact { 20.0 } else { 23.0 }, 650.0))
                .color(ink()),
        )
}

fn portal(s: &State) -> El {
    let link = pressable(
        row()
            .key("discord-developer-portal")
            .center_y()
            .gap(6.0)
            .h(27.0)
            .role("link")
            .label("Open Discord Developer Portal")
            .focusable(true)
            .press_on_return()
            .focus_ring(1.0, 2.0, s.tint.accent())
            .radius(4.0)
            .on_press_tx(|_: &mut State, tx| {
                let _ = tx.open_url(PORTAL);
            })
            .child(
                text("Open Developer Portal")
                    .font(TextStyle::new(13.0, 590.0))
                    .color(s.tint.accent()),
            )
            .child(icon(&EXTERNAL, 14.0).color(s.tint.accent())),
    );
    col().w_full().gap(4.0)
        .child(help(if s.discord.has_token || s.discord.ready {
            "Invite the bot to your server and get its token from the Bot page in the Discord Developer Portal."
        } else {
            "Use microphone opens local mode with your mic off. Add a bot later in Settings → Connection."
        }))
        .child(row().w_full().child(link))
}

pub(super) fn input_frame(s: &State, key: &str) -> El {
    row()
        .w_full()
        .h(42.0)
        .px(11.0)
        .center_y()
        .gap(9.0)
        .radius(9.0)
        .fill(base())
        .border(1.0, rim())
        .focus_ring_for(key, 1.5, 1.0, s.tint.accent())
}

fn token(s: &State) -> El {
    let bot = &s.discord;
    let placeholder = if bot.has_token {
        "Leave blank to keep the saved token"
    } else {
        "Paste your bot token"
    };
    let editor = text_input(&bot.token, type_::BODY)
        .key(TOKEN)
        .label("Bot token")
        .placeholder(placeholder, dim())
        .single_line()
        .secure()
        .revealed(false)
        .color(ink())
        .grow(1.0)
        .min_w(0.0)
        .autofocus()
        .read_only(bot.busy || !bot.available)
        .disabled(bot.busy || !bot.available)
        .on_edit(|s: &mut State| &mut s.discord.token);
    let mut frame = input_frame(s, TOKEN)
        .child(icon(&integrations::SAFETY, 17.0).color(muted()))
        .child(editor);
    if !bot.token.text.is_empty() && !bot.busy && bot.available {
        frame = frame.child(pressable(
            el().key("discord-token-clear")
                .size(25.0, 25.0)
                .center()
                .radius(6.0)
                .role("button")
                .label("Clear entered token")
                .focusable(true)
                .focus_ring(1.0, 1.0, s.tint.accent())
                .press_on_return()
                .on_press_tx(|s: &mut State, tx| {
                    s.discord.token = TextEdit::new("").secure();
                    tx.focus(TOKEN, true);
                })
                .child(icon(&CLEAR, 15.0).color(muted())),
        ));
    }
    col()
        .w_full()
        .gap(7.0)
        .child(text("Bot token").font(type_::BODY).color(ink()))
        .child(frame)
        .child(help(
            "Kiku saves your token as plain text in .env. Keep it private.",
        ))
}

fn server(s: &State) -> El {
    let editor = text_input(&s.discord.guild_id, type_::BODY)
        .key(SERVER)
        .label("Server ID (optional)")
        .placeholder("Detect automatically", dim())
        .single_line()
        .color(ink())
        .w_full()
        .read_only(s.discord.busy || !s.discord.available)
        .disabled(s.discord.busy || !s.discord.available)
        // A token pasted into the adjacent, visible field must never appear.
        .on_input_paste(|_: &mut State, content, _| {
            content.text().len() > 20 || !content.text().bytes().all(|b| b.is_ascii_digit())
        })
        .on_input_key(|_: &mut State, event, _| {
            !event.mods.ctrl
                && matches!(&event.key, Key::Text(t) if !t.bytes().all(|b| b.is_ascii_digit()))
        })
        .on_edit(|s: &mut State| &mut s.discord.guild_id);
    col().w_full().gap(7.0)
        .child(row().w_full().gap(8.0).center_y()
            .child(text("Server ID").font(type_::BODY).color(ink()))
            .child(text("Optional").font(type_::LABEL).color(dim())))
        .child(input_frame(s,SERVER).child(editor))
        .child(help("Leave blank for one server. For multiple servers, enable Developer Mode in Discord and use Copy Server ID."))
}

fn detail(s: &State) -> El {
    let bot = &s.discord;
    let raw = bot.detail.trim();
    let secret = bot.token.text.trim();
    let message = if secret.len() >= 8 && raw.contains(secret) {
        "Check the bot credentials and try again."
    } else if raw.is_empty() {
        &bot.status
    } else {
        raw
    };
    help(message.to_owned())
        .role(if bot.failed { "alert" } else { "status" })
        .color(ink())
}

fn dismiss(s: &mut State) {
    if !s.discord.busy {
        discord_bot::later(s);
    }
}

fn footer(s: &State) -> El {
    let bot = &s.discord;
    let ready = bot.available && !bot.busy && (bot.has_token || !bot.token.text.trim().is_empty());
    let exit = if bot.ready { "Cancel" } else if !bot.has_token { "Use microphone" } else { "Later" };
    let next = if bot.busy {
        "Saving…"
    } else if bot.ready && (!bot.local_only || s.joined || !bot.managed) {
        "Save for next start"
    } else {
        "Save and connect"
    };
    row()
        .w_full()
        .center_y()
        .gap(10.0)
        .child(el().grow(1.0))
        .child(action(
            s,
            "discord-later",
            exit,
            !bot.busy,
            false,
            |st, _| dismiss(st),
        ))
        .child(action(s, "discord-save", next, ready, true, |st, _| {
            discord_bot::save(st)
        }))
}

pub(super) fn overlay(s: &State, root: El, width: f32, height: f32) -> El {
    if !s.discord.dialog {
        return root;
    }
    let compact = width < 560.0 || height < 630.0;
    let gap = if compact { 12.0 } else { 18.0 };
    let top = if width < 680.0 { 32.0 } else { 58.0 };
    let margin = if compact { 12.0 } else { 24.0 };
    let mut form = col().w_full().gap(gap);
    if s.discord.failed || s.discord.busy {
        form = form.child(detail(s).key("discord-form-feedback"));
    } else if s.discord.ready {
        form = form.child(
            help("The bot is running. Saved changes apply the next time it starts.")
                .key("discord-form-feedback"),
        );
    }
    form = form
        .child(token(s).key("discord-token-field"))
        .child(server(s).key("discord-server-field"))
        .child(portal(s).key("discord-instructions"));
    let dialog = card_frame(s, "discord-setup")
        .key("discord-setup")
        .role("dialog")
        .label("Discord setup")
        .modal(false, dismiss)
        .w((width - 2.0 * margin).min(510.0))
        .max_h((height - top - 2.0 * margin).max(0.0))
        .min_h(0.0)
        .padding(if compact { 16.0 } else { 24.0 })
        .gap(gap)
        .child(title(s, compact))
        .child(
            col()
                .key("discord-form")
                .w_full()
                .min_h(0.0)
                .shrink()
                .scroll(rune::ScrollSpec::default())
                .child(form),
        )
        .child(el().w_full().h(1.0).fill(line()))
        .child(footer(s));
    root.child(
        col()
            .key("discord-overlay")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .fill(base().alpha(0.80))
            .child(el().w_full().h(top).window_drag())
            .child(el().grow(1.0).min_h(0.0).w_full().center().child(dialog)),
    )
}

pub(super) fn notice(s: &State) -> El {
    let bot = &s.discord;
    if bot.dialog || bot.ready || !(bot.skipped || bot.failed || bot.starting) {
        return el().key("discord-notice-slot").size(0.0, 0.0);
    }
    let message = if bot.local_only && bot.starting {
        "Preparing local voice…"
    } else if bot.local_only && bot.failed {
        "Local voice could not start"
    } else if bot.starting {
        match bot.status.as_str() {
            "Stopping" => "Stopping Discord bot…",
            "Reconnecting" => "Reconnecting to Discord…",
            "Checking server" => "Checking Discord server…",
            _ => "Starting Discord bot…",
        }
    } else if bot.failed {
        "Discord could not connect"
    } else {
        "Discord setup skipped. Finish in Settings → Connection."
    };
    let button = if bot.starting || bot.failed || !bot.available {
        action(
            s,
            "discord-notice-open",
            "Connection",
            true,
            false,
            |st, tx| {
                Destination::Settings(SettingsSection::Connection).visit(st);
                tx.scroll_into_view("discord-connection");
            },
        )
    } else {
        action(
            s,
            "discord-notice-open",
            "Set up Discord",
            !bot.busy,
            false,
            |st, _| discord_bot::open(st),
        )
    };
    row()
        .key("discord-notice")
        .w_full()
        .px(14.0)
        .py(7.0)
        .center_y()
        .gap(10.0)
        .fill(panel())
        .border(1.0, line())
        .child(icon(&LINK, 17.0).color(s.tint.accent()))
        .child(
            text(message)
                .role("status")
                .font(type_::BODY)
                .color(ink())
                .grow(1.0)
                .min_w(0.0)
                .wrap_anywhere(),
        )
        .child(button)
}

pub(super) fn card(s: &State) -> El {
    let bot = &s.discord;
    let idle = bot.available && !bot.busy && !bot.starting;
    let mut header = row()
        .w_full()
        .center_y()
        .gap(9.0)
        .child(icon(&LINK, 18.0).color(s.tint.accent()))
        .child(
            text("Discord bot")
                .font(TextStyle::new(16.0, 620.0))
                .color(ink()),
        )
        .child(el().grow(1.0));
    if !bot.status.is_empty() {
        header = header.child(
            text(bot.status.clone())
                .key("discord-status")
                .role("status")
                .font(type_::LABEL)
                .color(if bot.ready { s.tint.accent() } else { muted() })
                .min_w(0.0)
                .shrink()
                .wrap_anywhere(),
        );
    }
    let startup = switch(
        s,
        "discord-auto-start",
        bot.auto_start,
        "Start with Studio",
        |st| {
            if st.discord.available && !st.discord.busy && !st.discord.starting {
                discord_bot::toggle(st);
            }
        },
    )
    .press_on_return()
    .focus_ring(1.5, 2.0, s.tint.accent())
    .opacity(if idle { 1.0 } else { 0.55 })
    .disabled(!idle);
    let mut panel = card_frame(s, "discord-connection")
        .key("discord-connection")
        .child(header);
    if !bot.detail.is_empty() {
        panel = panel.child(detail(s).key("discord-connection-feedback"));
    }
    let hint = if !bot.available && bot.detail.is_empty() {
        Some("This connection is managed outside Studio.")
    } else if bot.local_only && bot.ready {
        Some("Local voice is ready. Set up Discord to connect a bot after your conversation.")
    } else if !bot.has_token && !bot.ready && bot.detail.is_empty() {
        Some("Add a bot token in Discord setup to start the bot here.")
    } else if bot.available && bot.ready && !bot.managed {
        Some("This bot was started outside Studio. Stop it where it was started.")
    } else if bot.ready && bot.managed && s.joined {
        Some("Leave the call before stopping the bot.")
    } else {
        None
    };
    if let Some(value) = hint {
        panel = panel.child(help(value).key("discord-connection-hint"));
    }
    let mut actions = row().w_full().gap(10.0).flex_wrap().child(action(
        s,
        "discord-open",
        if bot.has_token {
            "Edit setup"
        } else {
            "Set up Discord"
        },
        idle,
        !bot.has_token,
        |st, _| discord_bot::open(st),
    ));
    if !bot.ready {
        actions = actions.child(action(
            s,
            "discord-start",
            if bot.starting {
                match bot.status.as_str() {
                    "Stopping" => "Stopping…",
                    "Reconnecting" => "Reconnecting…",
                    _ => "Starting…",
                }
            } else {
                "Start bot"
            },
            idle && bot.has_token,
            bot.has_token,
            |st, _| discord_bot::start(st),
        ));
    } else if bot.managed && !bot.local_only {
        actions = actions.child(action(
            s,
            "discord-stop",
            "Stop bot",
            idle && !s.joined,
            false,
            |st, _| discord_bot::stop(st),
        ));
    }
    panel
        .child(
            row()
                .key("discord-startup-row")
                .w_full()
                .center_y()
                .gap(9.0)
                .child(
                    text("Start with Studio")
                        .font(type_::BODY)
                        .color(ink())
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap_anywhere(),
                )
                .child(
                    text(if bot.auto_start { "On" } else { "Off" })
                        .font(type_::LABEL)
                        .color(muted()),
                )
                .child(startup),
        )
        .child(actions.key("discord-connection-actions"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{KeyEvent, Runtime};

    fn start(size: (f32, f32)) -> Runtime<State> {
        let mut s = State::default();
        seed_workspace(&mut s);
        s.discord.dialog = true;
        s.animations = false;
        let mut rt = Runtime::new(s, view, size, rune::Env::new(true, 1.0));
        rt.use_clipboard(&rune::clipboard::memory());
        rt.frame(0.0);
        rt
    }

    fn key(rt: &mut Runtime<State>, key: Key) {
        rt.key(KeyEvent {
            key,
            mods: Default::default(),
        });
        rt.frame(0.1);
    }

    fn enabled(rt: &Runtime<State>, key: &str) -> bool {
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some(key) && e.focusable)
    }

    #[test]
    fn token_never_appears_in_accessibility_inspection_debug_or_copy() {
        const EXAMPLE: &str = "synthetic-only.never-a-credential.example";
        let mut rt = start((1100., 760.));
        let clipboard = rune::clipboard::memory();
        rt.use_clipboard(&clipboard);
        assert!(!enabled(&rt, "discord-save"));
        rt.click(TOKEN);
        rt.paste(EXAMPLE);
        rt.frame(0.1);
        assert!(enabled(&rt, "discord-save"));
        let token = &rt.state.discord.token;
        assert!(token.is_secure() && token.is_masked() && token.text == EXAMPLE);
        assert!(!token.has_history());
        assert!(!token.display().0.contains(EXAMPLE));
        assert!(!format!("{token:?}").contains(EXAMPLE));
        let elements = rt.elements();
        let field = elements
            .iter()
            .find(|e| e.key.as_deref() == Some(TOKEN))
            .unwrap();
        assert!(rt.element_is_secure(&field.path) && field.text.is_none());
        assert!(!format!("{elements:?}").contains(EXAMPLE));
        assert!(!rt.accessibility_json().to_string().contains(EXAMPLE));
        for ch in ['a', 'c', 'x', 'z'] {
            key(&mut rt, Key::Command(ch));
        }
        assert!(rt.state.discord.token.text == EXAMPLE);
        assert_eq!(clipboard.revision(), 0);
        rt.click(SERVER);
        rt.paste(EXAMPLE);
        rt.frame(0.2);
        assert!(rt.state.discord.guild_id.text.is_empty());
        rt.paste("10000000000000001");
        rt.frame(0.3);
        assert_eq!(rt.state.discord.guild_id.text, "10000000000000001");
        rt.click("discord-token-clear");
        assert!(rt.state.discord.token.text.is_empty() && rt.state.discord.token.is_secure());
        assert!(!enabled(&rt, "discord-save"));
    }

    #[test]
    fn modal_traps_keyboard_and_background_and_esc_clears_the_draft() {
        let mut rt = start((1100., 760.));
        rt.click(TOKEN);
        let [x, y, w, h] = rt.presented("Settings").unwrap().0;
        rt.pointer_down(x + w / 2., y + h / 2.);
        rt.pointer_up(x + w / 2., y + h / 2.);
        rt.frame(0.1);
        assert!(rt.state.tab == Tab::Overview && rt.state.discord.dialog);
        rt.click(TOKEN);
        let mut visited = Vec::new();
        for _ in 0..10 {
            key(&mut rt, Key::Tab);
            if let Some(key) = rt.presented_focus_key() {
                assert!(key.starts_with("discord-"), "unexpected focus on {key}");
                visited.push(key.to_owned());
            }
        }
        for expected in [TOKEN, SERVER, "discord-later", "discord-developer-portal"] {
            assert!(
                visited.iter().any(|k| k == expected),
                "missing {expected} in {visited:?}"
            );
        }
        rt.click(TOKEN);
        rt.paste("example-for-escape");
        rt.frame(0.2);
        key(&mut rt, Key::Escape);
        assert!(!rt.state.discord.dialog && rt.state.discord.token.text.is_empty());
        assert!(rt.presented("discord-notice-open").is_some());
        rt.click("discord-notice-open");
        assert!(rt.state.discord.dialog);
    }

    #[test]
    fn busy_setup_cannot_change_or_dismiss_and_existing_credentials_stay_hidden() {
        let mut rt = start((1100., 760.));
        rt.update(|st, _| {
            st.discord.busy = true;
            st.discord.has_token = true;
            st.discord.ready = true;
        });
        rt.frame(0.1);
        for key in [TOKEN, SERVER, "discord-later", "discord-save"] {
            assert!(!enabled(&rt, key), "{key}");
        }
        key(&mut rt, Key::Escape);
        assert!(rt.state.discord.dialog);
        rt.update(|st, _| st.discord.busy = false);
        rt.frame(0.3);
        assert!(rt.state.discord.token.text.is_empty());
        assert!(enabled(&rt, "discord-save"));
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("Save for next start") && tree.contains("Cancel"));
        rt.click("discord-later");
        assert!(rt.presented("discord-notice").is_none());
    }

    #[test]
    fn dialog_and_controls_stay_within_the_window_and_keep_the_actions_pinned() {
        for size in [(420., 480.), (700., 500.), (1100., 720.)] {
            let mut rt = start(size);
            let save = rt.presented("discord-save").unwrap().0;
            let later = rt.presented("discord-later").unwrap().0;
            for key in [
                "discord-setup",
                TOKEN,
                SERVER,
                "discord-developer-portal",
                "discord-later",
                "discord-save",
            ] {
                rt.update(move |_, tx| tx.scroll_into_view(key));
                rt.frame(0.1);
                rt.frame(0.5);
                let [x, y, w, h] = rt
                    .presented(key)
                    .unwrap_or_else(|| panic!("missing {key}"))
                    .0;
                assert!(
                    x > 0. && y > 0. && w > 0. && h > 0. && x + w <= size.0 && y + h <= size.1,
                    "{key} at {x},{y} {w}×{h} on {size:?}"
                );
                assert_eq!(save, rt.presented("discord-save").unwrap().0);
                assert_eq!(later, rt.presented("discord-later").unwrap().0);
            }
            rt.update(|_, tx| tx.scroll_into_view("discord-developer-portal"));
            rt.frame(0.2);
            rt.frame(0.6);
            rt.click("discord-developer-portal");
            assert_eq!(rt.take_url_requests(), vec![PORTAL]);
        }
    }

    #[test]
    fn connection_card_distinguishes_studio_owned_and_external_bots() {
        let mut rt = start((1100., 990.));
        rt.update(|st, _| {
            st.discord.dialog = false;
            st.discord.skipped = true;
            st.tab = Tab::Settings;
            st.settings_section = SettingsSection::Connection;
        });
        rt.frame(0.2);
        assert!(enabled(&rt, "discord-open") && enabled(&rt, "discord-auto-start"));
        assert!(!enabled(&rt, "discord-start"));
        rt.update(|st, _| st.discord.has_token = true);
        rt.frame(0.4);
        assert!(enabled(&rt, "discord-start"));
        rt.update(|st, _| {
            st.discord.starting = true;
            st.discord.skipped = false;
        });
        rt.frame(0.6);
        assert!(rt.presented("discord-notice").is_some() && !enabled(&rt, "discord-start"));
        rt.update(|st, _| {
            st.discord.starting = false;
            st.discord.ready = true;
            st.discord.managed = false;
        });
        rt.frame(0.8);
        assert!(rt.presented("discord-notice").is_none() && rt.presented("discord-stop").is_none());
        rt.update(|st, _| st.discord.managed = true);
        rt.frame(1.0);
        assert!(enabled(&rt, "discord-stop"));
        rt.update(|st, _| st.joined = true);
        rt.frame(1.2);
        assert!(!enabled(&rt, "discord-stop"));
    }

    #[test]
    fn startup_notices_link_to_the_connection_card_and_external_settings_are_read_only() {
        for failed in [false, true] {
            let mut rt = start((420., 480.));
            rt.update(move |st, _| {
                st.discord.dialog = false;
                st.discord.starting = !failed;
                st.discord.failed = failed;
                st.discord.available = false;
                st.discord.has_token = true;
                st.discord.detail = "Check your installation before restarting.".into();
            });
            rt.frame(0.1);
            rt.click("discord-notice-open");
            rt.frame(0.5);
            assert!(
                rt.state.tab == Tab::Settings
                    && rt.state.settings_section == SettingsSection::Connection
            );
            assert!(!rt.state.discord.dialog);
            for key in ["discord-open", "discord-auto-start", "discord-start"] {
                assert!(rt.presented(key).is_some());
                assert!(!enabled(&rt, key));
            }
        }
    }
}
