//! The same session controls appear first on Overview and Call.
use super::*;
use brain::NodeKind;
use navigation::{ARROW, HANG_UP, PHONE};
use rune::TextStyle;

pub(super) fn call_control(s: &State, key: &'static str) -> El {
    let action = call_action(s);
    let (label, glyph) = match action {
        CallAction::Local => (
            if s.offline {
                if s.discord.starting {
                    "Preparing voice…"
                } else {
                    "Prepare voice"
                }
            } else {
                "Start conversation"
            },
            &ICON_MIC,
        ),
        CallAction::OpenSettings => ("Set target user", &ICON_SETTINGS),
        CallAction::Leave => ("Leave call", &HANG_UP),
        CallAction::JoinUser => ("Join user", &PHONE),
    };
    let primary = action != CallAction::Leave;
    let fg = if primary { base() } else { ink() };
    let mut button = row()
        .key(key)
        .label(label)
        .role("button")
        .focusable(true)
        .h(34.0)
        .center()
        .px(13.0)
        .gap(8.0)
        .radius(9.0)
        .on_press_tx(move |st: &mut State, tx| {
            if call_action(st) == CallAction::OpenSettings {
                open_connection(st);
                tx.focus("target-user", true);
                tx.scroll_into_view("target-user");
            } else if !st.brain_ui.dev {
                run_call_action(st);
            }
        })
        .child(icon(glyph, 16.0).color(fg))
        .child(text(label).font(TextStyle::new(13.0, 600.0)).color(fg));
    if action == CallAction::OpenSettings {
        button = button.child(icon(&ARROW, 14.0).color(fg));
    }
    if primary {
        accent_button(s, button, false, key)
    } else {
        controls::button(s, key, button)
    }
}

pub(super) fn session(s: &State, reduced: bool) -> El {
    let overview = s.tab == Tab::Overview;
    let key = if overview {
        "voice-join"
    } else {
        "call-action"
    };
    let title = if s.local.selected {
        "Local microphone".into()
    } else if s.joined && !s.call_channel.is_empty() {
        s.call_channel.clone()
    } else if s.joined {
        "In a call".into()
    } else {
        "No active call".into()
    };
    let detail = match call_action(s) {
        CallAction::Local => "Microphone off  ·  Cascade".into(),
        CallAction::Leave if s.local.ready => {
            format!("Listening  ·  {}  ·  Cascade", call_duration(s))
        }
        CallAction::Leave if s.local.active => "Preparing voice models…".into(),
        CallAction::OpenSettings => {
            "Set a target user or choose a Discord voice channel.".to_string()
        }
        CallAction::JoinUser => {
            "Join your target user’s current channel or choose another one.".to_string()
        }
        CallAction::Leave => format!(
            "Connected  ·  {}  ·  {}",
            call_duration(s),
            pipeline_label(s.duplex)
        ),
    };
    let mut actions = row()
        .w_full()
        .gap(9.0)
        .center_y()
        .flex_wrap()
        .child(call_control(s, key));
    if let Some(open) = waifu::call_view::launcher(s) {
        actions = actions.child(open);
    }
    if overview {
        let label = if s.local.selected {
            "Microphone settings"
        } else if s.joined {
            "Call details"
        } else {
            "Browse channels"
        };
        actions = actions.child(controls::button(
            s,
            "overview-call",
            row()
                .role("button")
                .label(label)
                .focusable(true)
                .h(34.0)
                .px(12.0)
                .gap(8.0)
                .radius(9.0)
                .center()
                .on_press(|st: &mut State| Destination::Page(Tab::Call).visit(st))
                .child(icon(if s.local.selected { &ICON_MIC } else { &PHONE }, 16.0).color(ink()))
                .child(text(label).font(type_::LABEL).color(ink()))
                .child(icon(&ARROW, 14.0).color(muted())),
        ));
    } else if call_action(s) == CallAction::JoinUser {
        actions = actions.child(navigation::link(
            s,
            "call-target-settings",
            Destination::Settings(SettingsSection::Connection),
        ));
    }
    let body = col()
        .grow(1.0)
        .min_w(210.0)
        .w(210.0)
        .padding(20.0)
        .gap(15.0)
        .child(
            col()
                .w_full()
                .gap(5.0)
                .child(
                    row()
                        .w_full()
                        .center_y()
                        .gap(9.0)
                        .child(
                            icon(if s.local.selected { &ICON_MIC } else { &PHONE }, 21.0)
                                .color(s.tint.accent()),
                        )
                        .child(
                            text(title)
                                .font(TextStyle::new(20.0, 640.0))
                                .color(ink())
                                .min_w(0.0)
                                .grow(1.0)
                                .max_lines(1)
                                .truncate(),
                        ),
                )
                .child(
                    text(detail)
                        .font(type_::BODY)
                        .color(muted())
                        .w_full()
                        .max_lines(3),
                ),
        )
        .child(actions);
    // Keep the call buttons in the same row while the first avatar frame loads.
    let mut banner = row().w_full().center_y().flex_wrap().child(body);
    if let Some(avatar) = s.waifu.miniature() {
        banner = banner.child(pressable(
            avatar
                .key("waifu-mini")
                .role("button")
                .label("Open Kiku Waifu")
                .focusable(true)
                .radius(10.0)
                .on_press(|st: &mut State| Destination::Page(Tab::Waifu).visit(st)),
        ));
    }
    ribbon_banner(s, reduced, banner)
}

fn heading(symbol: &'static Icon, name: &str) -> El {
    row()
        .center_y()
        .gap(9.0)
        .child(icon(symbol, 19.0).color(ink()))
        .child(
            text(name.to_string())
                .font(TextStyle::new(16.0, 620.0))
                .color(ink()),
        )
}

fn rule() -> El {
    el().w_full().h(1.0).fill(line())
}

fn stage(s: &State, name: &str, glyph: &'static Icon, model: Option<&ModelRow>, key: String) -> El {
    let dot = el()
        .size(32.0, 32.0)
        .radius(16.0)
        .center()
        .fill(raised())
        .border(1.0, rim())
        .child(icon(glyph, 17.0).color(s.tint.accent()));
    let selected_voice = if name == "Voice" {
        s.tts_view["models"].as_array().and_then(|list| list.iter()
            .find(|row| row["id"] == s.tts_view["model"]))
            .and_then(|row| row["label"].as_str())
    } else {None};
    let sub = if let Some(label) = selected_voice {
        label.to_owned()
    } else if let Some(m) = model {
        match m.vram_estimate_mb {
            Some(mb) if mb > 0 && m.loaded => format!("{} · ~{:.1} GiB VRAM", m.label, mb as f32 / 1024.0),
            Some(mb) if mb > 0 => format!("{} · ~{:.1} GiB if loaded", m.label, mb as f32 / 1024.0),
            _ => m.label.clone(),
        }
    } else if !s.models_valid {
        match name {
            "Speech recognition" => "Transcribes incoming speech",
            "Conversation" => "Writes the reply",
            "Voice" => "Speaks the reply",
            _ => "Waiting for model status",
        }
        .into()
    } else {
        "No model selected".into()
    };
    let mut stage = row()
        .w_full()
        .key(key)
        .center_y()
        .gap(12.0)
        .h(50.0)
        .child(dot)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(name.to_string())
                        .font(TextStyle::new(13.0, 570.0))
                        .color(ink())
                        .w_full()
                        .max_lines(1)
                        .truncate(),
                )
                .child(
                    text(sub)
                        .font(type_::LABEL)
                        .color(muted())
                        .w_full()
                        .max_lines(1)
                        .truncate(),
                ),
        );
    if let Some(model) = model {
        stage = stage.child(status_chip(model));
    }
    stage
}

fn pipeline(s: &State) -> El {
    let mut body = card_frame(s, "pipeline")
        .gap(12.0)
        .child(
            row()
                .w_full()
                .center_y()
                .flex_wrap()
                .gap(8.0)
                .child(heading(&ICON_DUPLEX, "Voice pipeline"))
                .child(el().grow(1.0))
                .child(
                    text(if voice_roles::shared(s,"dialog") { "2-stage cascade" } else { pipeline_label(s.uses_duplex()) })
                        .font(type_::LABEL)
                        .color(muted()),
                ),
        )
        .child(rule());
    let mut stages = col().w_full().min_h(169.0);
    if s.uses_duplex() {
        let model = s.models.iter().find(|m| !m.component && m.active);
        stages = stages
            .child(stage(
                s,
                "Speech to speech",
                &ICON_DUPLEX,
                model,
                "overview-duplex".into(),
            ))
            .child(
                text("One model listens and speaks. The memory model runs separately.")
                    .font(type_::LABEL)
                    .color(muted())
                    .w_full()
                    .max_lines(3),
            )
            .child(
                row()
                    .w_full()
                    .pt(15.0)
                    .center_y()
                    .gap(8.0)
                    .flex_wrap()
                    .child(
                        text(if s.asr_sidecar {
                            "Brain transcription on"
                        } else {
                            "Brain transcription off"
                        })
                        .font(type_::LABEL)
                        .color(muted()),
                    )
                    .child(el().grow(1.0))
                    .child(navigation::link(
                        s,
                        "overview-voice-settings",
                        Destination::Settings(SettingsSection::Voice),
                    )),
            );
    } else {
        let components = cascade_components(s);
        for (i, field) in [Field::Recognition, Field::Conversation, Field::Voice]
            .into_iter()
            .enumerate()
        {
            let rank = field.model_role().unwrap();
            if rank == 1 && voice_roles::shared(s,"dialog") { continue; }
            let (name, glyph) = (field.label(), field.glyph(""));
            if i > 0 {
                stages = stages.child(
                    el().w(1.0)
                        .h(19.0)
                        .my(-6.0)
                        .ml(16.0)
                        .fill(s.tint.accent().alpha(0.3)),
                );
            }
            let m = components
                .iter()
                .copied()
                .find(|m| m.active && role_rank(&m.role) == rank);
            stages = stages.child(stage(s, name, glyph, m, format!("overview-stage-{rank}")));
            if rank==3 && voice_roles::lab(s).is_some(){ stages=stages.child(voice_roles::note(s)); }
        }
    }
    if !s.local.selected {
        body = body.child(
            row()
                .w_full()
                .center_y()
                .gap(10.0)
                .child(
                    text("Semi-full-duplex")
                        .font(type_::BODY)
                        .color(ink())
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(switch(
                    s,
                    "duplex",
                    s.duplex,
                    "Semi-full-duplex",
                    |st: &mut State| {
                        if st.brain_ui.dev {
                            st.duplex = !st.duplex;
                        } else {
                            set_duplex(st, !st.duplex);
                        }
                    },
                )),
        );
    }
    body.child(stages).child(rule()).child(
        row()
            .w_full()
            .gap(8.0)
            .flex_wrap()
            .child(navigation::link(
                s,
                "overview-models",
                Destination::Page(Tab::Models),
            ))
            .child(navigation::link(
                s,
                "overview-voice-test",
                Destination::Tests(TestCenterView::VoiceTest),
            )),
    )
}

fn graph_card(s: &State) -> El {
    let mut people = 0;
    let mut memories = 0;
    let mut review = 0;
    for n in s.brain.graph().nodes() {
        people += usize::from(n.kind == NodeKind::Person);
        memories += usize::from(n.kind == NodeKind::Memory);
        review += usize::from(n.kind == NodeKind::Candidate || n.status == "review");
    }
    let mut stats = row().w_full().gap(12.0).center_y();
    for (i, (name, n)) in [
        ("People", people),
        ("Memories", memories),
        ("Review", review),
    ]
    .into_iter()
    .enumerate()
    {
        if i > 0 {
            stats = stats.child(el().w(1.0).h(33.0).fill(line()));
        }
        let count = if s.brain.graph().node_count() == 0 && !s.brain_live {
            "–".into()
        } else {
            n.to_string()
        };
        stats = stats.child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    text(count)
                        .font(TextStyle::new(23.0, 620.0))
                        .color(s.tint.accent()),
                )
                .child(text(name).font(type_::LABEL).color(muted())),
        );
    }
    let mut panel = card_frame(s, "overview-brain")
        .gap(16.0)
        .child(
            row()
                .w_full()
                .center_y()
                .gap(8.0)
                .child(heading(&ICON_BRAIN, "Brain"))
                .child(el().grow(1.0))
                .child(controls::button(
                    s,
                    "open-brain",
                    row()
                        .role("button")
                        .label("Open Brain")
                        .focusable(true)
                        .h(32.0)
                        .px(10.0)
                        .gap(8.0)
                        .radius(8.0)
                        .center()
                        .on_press(|st: &mut State| Destination::Page(Tab::Brain).visit(st))
                        .child(text("Open Brain").font(type_::LABEL).color(ink()))
                        .child(icon(&ARROW, 14.0).color(muted())),
                )),
        )
        .child(stats);
    // Keep the memory models next to the graph, outside the three voice stages.
    let mut first = true;
    for model in cascade_components(s)
        .into_iter()
        .filter(|m| m.active && !matches!(role_rank(&m.role), 0 | 1 | 3))
        .filter(|m| !(m.role=="brain" && voice_roles::shared(s,"brain")))
    {
        if first {
            panel = panel.child(rule());
            first = false;
        }
        let (name, glyph) = model_role_display(&model.role);
        panel = panel.child(stage(
            s,
            name,
            glyph,
            Some(model),
            format!("ov-cascade-{}", model.id),
        ));
    }
    panel
}

fn resources(s: &State) -> El {
    let valid = s.gpu_reading_valid && s.vram_total_gb > 0.0;
    let ratio = if valid {
        (s.vram_used_gb / s.vram_total_gb).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let status = match s.resident_models["state"].as_str() {
        Some("blocked") => "Setup incomplete",
        Some("paused") => "Paused",
        Some("warming") => "Starting",
        Some("standby") => "Not all models loaded",
        Some("ready" | "configured") => "Configured",
        _ => "Status unavailable",
    };
    let mut card = card_frame(s, "resources")
        .gap(12.0)
        .child(
            row()
                .w_full()
                .center_y()
                .gap(8.0)
                .flex_wrap()
                .child(heading(&controls::GPU, "GPU memory"))
                .child(el().grow(1.0))
                .child(
                    text(if valid {
                        vram_text(s)
                    } else {
                        "Unavailable".into()
                    })
                    .font(type_::LABEL)
                    .color(muted()),
                ),
        )
        .child(meter(s, ratio));
    if s.gpu_reading_valid {
        card = card.child(
            row()
                .w_full()
                .center_y()
                .gap(8.0)
                .child(
                    text(format!("Load {:.0}%  ·  {}", s.gpu_load, temp_text(s)))
                        .font(type_::LABEL)
                        .color(muted()),
                )
                .child(el().grow(1.0))
                .child(
                    text(if valid {
                        format!("{:.0}% used", ratio * 100.0)
                    } else {
                        String::new()
                    })
                    .font(type_::LABEL)
                    .color(muted()),
                ),
        );
    }
    let (state, hot) = model_state(s);
    card.child(
        row()
            .w_full()
            .center_y()
            .gap(9.0)
            .child(
                text(if model_text(s) == "none" {
                    "No model selected".into()
                } else {
                    model_text(s)
                })
                .font(type_::BODY)
                .color(ink())
                .min_w(0.0)
                .grow(1.0)
                .max_lines(1)
                .truncate(),
            )
            .child(badge(state, hot)),
    )
    .child(rule())
    .child(
        row()
            .w_full()
            .center_y()
            .gap(8.0)
            .flex_wrap()
            .child(
                text(status)
                    .font(type_::LABEL)
                    .color(muted())
                    .grow(1.0)
                    .min_w(0.0)
                    .max_lines(2),
            )
            .child(navigation::link(
                s,
                "overview-loaded-models",
                Destination::Tests(TestCenterView::LoadedModels),
            )),
    )
}

pub(super) fn badge(label: impl Into<String>, hot: bool) -> El {
    row()
        .h(20.0)
        .px(7.0)
        .radius(10.0)
        .center()
        .gap(5.0)
        .fill(if hot { raised() } else { panel() })
        .border(1.0, line())
        .child(
            el().size(5.0, 5.0)
                .radius(2.5)
                .fill(if hot { ink() } else { dim() }),
        )
        .child(
            text(label.into())
                .font(TextStyle::new(10.0, 580.0))
                .color(if hot { ink() } else { muted() }),
        )
}

pub(super) fn overview(s: &State, reduced: bool, width: f32) -> El {
    let subtitle = if s.brain_ui.dev {
        "Demo workspace"
    } else if s.offline || s.snap.error.starts_with("bridge offline:") {
        "Bridge offline"
    } else if !s.snap.error.is_empty() {
        "Check connection"
    } else {
        "Live status"
    };
    let mut head = row()
        .w_full()
        .flex_wrap()
        .center_y()
        .gap(8.0)
        .child(
            col()
                .grow(1.0)
                .min_w(150.0)
                .child(page_title(Tab::Overview, "")),
        )
        .child(badge(subtitle, !s.offline && s.snap.error.is_empty()));
    if s.waifu.linked() {
        head = head.child(navigation::link(
            s,
            "overview-waifu",
            Destination::Page(Tab::Waifu),
        ));
    }
    let info = col()
        .w_full()
        .gap(16.0)
        .child(graph_card(s))
        .child(resources(s));
    let panels = if width >= 956.0 {
        row()
            .w_full()
            .gap(16.0)
            .items_start()
            .child(col().grow(1.25).min_w(0.0).child(pipeline(s)))
            .child(col().grow(1.0).min_w(0.0).child(info))
    } else {
        col().w_full().gap(16.0).child(pipeline(s)).child(info)
    };
    let page = col()
        .w_full()
        .gap(16.0)
        .child(head)
        .child(session(s, reduced));
    model_tasks::with_warnings(s,page).child(panels)
}
