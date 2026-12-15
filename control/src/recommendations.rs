//! Model recommendations are read-only until the user applies one specific setup.
use super::*;
use serde_json::{Value, json};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const PROFILES: [(&str, &str); 4] = [
    ("balanced", "Balanced"),
    ("responsive", "Fast replies"),
    ("voice", "Voice quality"),
    ("gaming", "Gaming"),
];
const VOICES: [&str; 4] = ["any", "design", "reference", "both"];
const LANGUAGES: [&str; 3] = ["", "en", "de"];

#[derive(Default)]
pub(super) struct Advisor {
    profile: usize,
    language: usize,
    voice: usize,
    group: bool,
    gpu_voice: bool,
    defaults_applied: bool,
    installed: bool,
    pub(super) filters: bool,
    choice: usize,
    revision_path: String,
    notice: String,
    error: String,
    checked: Option<Instant>,
    pending: Option<Pending>,
}

struct Pending {
    path: String,
    saving: bool,
    result: JoinHandle<Result<Value, String>>,
}

fn path(s: &State) -> String {
    let a = &s.advisor;
    let mut url = format!(
        "/api/models/recommend?pipeline={}&profile={}&installedOnly={}",
        pipeline_name(s.duplex),
        PROFILES[a.profile].0,
        u8::from(a.installed)
    );
    if a.language > 0 {
        url.push_str(&format!("&language={}", LANGUAGES[a.language]));
    }
    if !s.duplex {
        url.push_str(&format!(
            "&speakers={}&voiceMode={}&gpuVoiceOnly={}",
            if a.group { "group" } else { "solo" },
            VOICES[a.voice],
            u8::from(a.gpu_voice)
        ));
        if !s.preferred_model.is_empty() {
            url.push_str("&preferred=");
            url.push_str(&bridge::encode_component(&s.preferred_model));
        }
    }
    url
}

fn saving(s: &State) -> bool {
    s.advisor.pending.as_ref().is_some_and(|job| job.saving)
}

// The first comparison should keep a configured GPU voice, including in
// Gaming. Once unpinned, leave it unpinned for this Studio session.
fn initial_voice(s: &mut State) {
    if !s.duplex && !s.advisor.defaults_applied && s.models_valid {
        s.advisor.defaults_applied = true;
        if s.preferred_model.is_empty() {
            if let Some(voice) = s.models.iter().find(|m| {
                m.role == "tts"
                    && m.active
                    && m.installed
                    && m.vram_estimate_mb.is_some_and(|mb| mb > 0)
            }) {
                s.preferred_model = voice.id.clone();
            }
        }
    }
}

pub(super) fn refresh(s: &mut State) {
    if !s.recommendations_open || s.brain_ui.dev || saving(s) {
        return;
    }
    initial_voice(s);
    let url = path(s);
    if s.advisor.revision_path != url {
        s.recommend = None;
        s.advisor.choice = 0;
        s.advisor.notice.clear();
    }
    if s.advisor.pending.is_some() {
        return;
    }
    s.advisor.error.clear();
    s.advisor.pending = Some(Pending {
        path: url.clone(),
        saving: false,
        result: std::thread::spawn(move || bridge::get(&url)),
    });
}

fn selected(s: &State) -> Option<&Value> {
    let result = &s.recommend.as_ref()?.result;
    result["choices"].as_array()?.get(s.advisor.choice)
}

fn can_apply(s: &State, choice: &Value) -> bool {
    s.advisor.pending.is_none()
        && !s.offline
        && !s.model_loading
        && !s.model_switching
        && choice["ready"].as_bool() == Some(true)
        && choice["selected"].as_bool() != Some(true)
        && choice["unavailable"].as_str().unwrap_or("").is_empty()
        && s.advisor.revision_path == path(s)
}

fn apply(s: &mut State) {
    let Some(choice) = selected(s) else { return };
    if !can_apply(s, choice) || s.brain_ui.dev {
        return;
    }
    let body = json!({"models":choice["models"],"revision":s.recommend.as_ref().unwrap().result["revision"]});
    let url = path(s);
    s.advisor.notice.clear();
    s.advisor.error.clear();
    s.advisor.pending = Some(Pending {
        path: url.clone(),
        saving: true,
        result: std::thread::spawn(move || bridge::post(&url, &body)),
    });
}

// One outstanding request at most. A selection made while a read is pending
// supersedes it, without letting the old response overwrite the new filters.
pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    if s.brain_ui.dev {
        return false;
    }
    let open = s.tab == Tab::Models && s.recommendations_open;
    if let Some(job) = &s.advisor.pending {
        if !job.result.is_finished() {
            tx.wake_after(Duration::from_millis(55));
            return false;
        }
        let job = s.advisor.pending.take().unwrap();
        let reply = job
            .result
            .join()
            .unwrap_or_else(|_| Err("Recommendation request interrupted.".into()));
        let current = path(s);
        s.advisor.checked = Some(Instant::now());
        if job.saving {
            s.recommend = None;
            s.advisor.choice = 0;
            match reply {
                Ok(data) => {
                    s.advisor.notice = if data["selected"] == true {
                        s.tts_edit_model.clear();
                        s.tts_reference_editor = None;
                        refresh_tts(s);
                        "Selection saved for the next call. Brain and voice presets are unchanged."
                    } else {
                        "Model switch requested. Check Loaded models for progress."
                    }
                    .into();
                    s.model_action_notice.clear();
                    refresh_models(s);
                }
                Err(message) => s.advisor.notice = message,
            }
            if open {
                refresh(s);
            }
        } else if job.path != current {
            if open {
                refresh(s);
            }
        } else {
            s.advisor.revision_path = current;
            let previous = selected(s).map(|c| c["models"].clone());
            s.recommend = match reply {
                Ok(data) => parse_recommend(&data, pipeline_name(s.duplex)),
                Err(message) => {
                    s.advisor.error = message;
                    None
                }
            };
            // Do not silently substitute an option on a refresh.
            if let Some(ids) = previous {
                let found = s
                    .recommend
                    .as_ref()
                    .and_then(|r| r.result["choices"].as_array())
                    .and_then(|choices| choices.iter().position(|c| c["models"] == ids));
                s.advisor.choice = found.unwrap_or(0);
                if found.is_none() {
                    s.advisor.notice =
                        "Previous option unavailable. Review the new suggestions.".into();
                }
            }
        }
        tx.wake_after(Duration::from_millis(30));
        return true;
    }
    if open
        && !s.offline
        && (s
            .advisor
            .checked
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(15))
            || (!s.advisor.revision_path.is_empty() && s.advisor.revision_path != path(s)))
    {
        refresh(s);
        tx.wake_after(Duration::from_millis(60));
        return true;
    }
    false
}

fn toggle(
    s: &State,
    key: &str,
    label: &str,
    active: bool,
    action: impl Fn(&mut State) + 'static,
) -> El {
    let fg = if active { ink() } else { muted() };
    let mut e = row()
        .key(key)
        .h(30.0)
        .center()
        .px(10.0)
        .radius(7.0)
        .role("button")
        .label(label.to_string())
        .checked(active)
        .aria_disabled(saving(s))
        .child(text(label.to_string()).font(type_::LABEL).color(fg));
    if !saving(s) {
        e = e.focusable(true).press_on_return().on_press(action);
    }
    controls::button(s, key, e)
        .fill(if active {
            s.tint.accent().alpha(0.15)
        } else {
            panel()
        })
        .border(
            1.0,
            if active {
                s.tint.accent().alpha(0.65)
            } else {
                line()
            },
        )
}

fn control_row(name: &str) -> El {
    row().w_full().center_y().gap(6.0).flex_wrap().child(
        text(name.to_string())
            .font(type_::LABEL)
            .color(muted())
            .w(105.0),
    )
}

fn filters(s: &State) -> El {
    let a = &s.advisor;
    let mut body = col().w_full().gap(7.0);
    let mut lang = control_row("Language");
    for (i, label) in ["Follow Studio", "English", "German"].iter().enumerate() {
        lang = lang.child(toggle(
            s,
            &format!("ad-language-{i}"),
            label,
            a.language == i,
            move |st| {
                st.advisor.language = i;
                refresh(st);
            },
        ));
    }
    body = body.child(lang);
    if !s.duplex {
        let speakers = control_row("Microphones")
            .child(toggle(s, "ad-solo", "One", !a.group, |st| {
                st.advisor.group = false;
                refresh(st);
            }))
            .child(toggle(s, "ad-group", "Multiple", a.group, |st| {
                st.advisor.group = true;
                refresh(st);
            }));
        let mut voices = control_row("Voice supports");
        for (i, label) in ["Any", "Voice Design", "Reference audio", "Both"]
            .iter()
            .enumerate()
        {
            voices = voices.child(toggle(
                s,
                &format!("ad-voice-{i}"),
                label,
                a.voice == i,
                move |st| {
                    st.advisor.voice = i;
                    refresh(st);
                },
            ));
        }
        body = body.child(speakers).child(voices);
        let mut pin = control_row("Keep selection").child(toggle(
            s,
            "ad-unpin",
            "None",
            s.preferred_model.is_empty(),
            |st| set_recommend_anchor(st, ""),
        ));
        for role in ["asr", "dialog", "tts"] {
            if let Some(m) = s.models.iter().find(|m| m.active && m.role == role && !m.id.starts_with("tts-api-")) {
                let id = m.id.clone();
                pin = pin.child(toggle(
                    s,
                    &format!("ad-pin-{role}"),
                    model_role_display(role).0,
                    s.preferred_model == id,
                    move |st| set_recommend_anchor(st, &id),
                ));
            }
        }
        body = body.child(pin);
    }
    let mut options = control_row("Limit results").child(toggle(
        s,
        "ad-installed",
        "Installed only",
        a.installed,
        |st| {
            st.advisor.installed = !st.advisor.installed;
            refresh(st);
        },
    ));
    if !s.duplex {
        options = options.child(toggle(
            s,
            "ad-gpu",
            "GPU-capable voice",
            a.gpu_voice,
            |st| {
                st.advisor.gpu_voice = !st.advisor.gpu_voice;
                refresh(st);
            },
        ));
    }
    body.child(options.child(model_action_button(
        s,
        "ad-reset",
        "Reset filters",
        !saving(s),
        |st| {
            st.advisor.language = 0;
            st.advisor.group = false;
            st.advisor.voice = 0;
            st.advisor.installed = false;
            st.advisor.gpu_voice = false;
            set_recommend_anchor(st, "");
        },
    )))
}

fn gib(v: &Value) -> String {
    match v.as_u64() {
        None => "Unknown".into(),
        Some(mb) if mb < 1024 => format!("{mb} MiB"),
        Some(mb) => format!("{:.2} GiB", mb as f64 / 1024.0),
    }
}
fn note(value: &str, color: rune::Color) -> El {
    text(value.to_string())
        .font(type_::LABEL)
        .color(color)
        .w_full()
        .max_lines(5)
}
fn budget(s: &State, data: &Value, choice: &Value) -> El {
    let b = &data["budget"];
    let mut bar = row().w_full().h(6.0).radius(3.0).fill(raised());
    if let (Some(free), Some(extra), Some(reserve)) = (
        b["freeMb"].as_u64(),
        choice["vramEstimateMb"].as_u64(),
        b["reserveMb"].as_u64(),
    ) {
        let projected = extra.min(free);
        let held = reserve.min(free - projected);
        for (size, color) in [
            (projected, s.tint.accent()),
            (held, oklch(0.78, 0.12, 78.0)),
            (free - projected - held, oklch(0.76, 0.11, 158.0)),
        ] {
            if size > 0 {
                bar = bar.child(el().grow(size as f32).h(6.0).fill(color));
            }
        }
    }
    let mut stats = row().w_full().flex_wrap().gap(10.0);
    for (name, amount, color) in [
        ("Free now", &b["freeMb"], muted()),
        ("Extra VRAM", &choice["vramEstimateMb"], s.tint.accent()),
        ("Reserve", &b["reserveMb"], oklch(0.82, 0.10, 78.0)),
        (
            "Left after reserve",
            &choice["remainingMb"],
            oklch(0.80, 0.10, 158.0),
        ),
    ] {
        stats = stats.child(
            col()
                .grow(1.0)
                .gap(2.0)
                .child(text(name).font(type_::LABEL).color(dim()))
                .child(text(gib(amount)).font(type_::BODY).color(color)),
        );
    }
    col().w_full().gap(9.0).child(stats).child(bar)
}

fn stage(s: &State, p: &Value) -> El {
    let role = p["role"].as_str().unwrap_or("");
    let (label, glyph) = model_role_display(if role == "s2s" {
        "speech-to-speech"
    } else {
        role
    });
    let title = p["label"].as_str().unwrap_or("Unknown model");
    let device = p["device"].as_str().unwrap_or("");
    let sub = p["detail"].as_str().unwrap_or("");
    let detail = if device.is_empty() {
        sub.to_string()
    } else {
        format!("{device} · {sub}")
    };
    let cost = if p["loaded"] == true {
        "Loaded".into()
    } else if p["extraMb"] == 0 {
        "0 MiB".into()
    } else {
        gib(&p["extraMb"])
    };
    row()
        .w_full()
        .center_y()
        .gap(10.0)
        .padding(10.0)
        .radius(8.0)
        .fill(panel())
        .child(icon(glyph, 18.0).color(s.tint.accent()))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(format!("{label}  ·  {title}"))
                        .font(type_::BODY)
                        .color(ink())
                        .w_full()
                        .max_lines(2)
                        .truncate(),
                )
                .child(
                    text(detail)
                        .font(type_::LABEL)
                        .color(muted())
                        .w_full()
                        .max_lines(2)
                        .truncate(),
                ),
        )
        .child(text(cost).font(type_::LABEL).color(muted()))
}

fn choice_view(s: &State, data: &Value, choice: &Value) -> El {
    let count = data["choices"].as_array().map_or(0, Vec::len);
    let mut options = row().w_full().center_y().flex_wrap().gap(6.0);
    for i in 0..count.min(3) {
        let name = ["Best match", "Option 2", "Option 3"][i];
        let label = format!("{name} · {}", gib(&data["choices"][i]["vramEstimateMb"]));
        options = options.child(toggle(
            s,
            &format!("ad-option-{i}"),
            &label,
            s.advisor.choice == i,
            move |st| {
                st.advisor.choice = i;
                st.advisor.notice.clear();
            },
        ));
    }
    let stats = &data["stats"];
    if let (Some(n), Some(fit)) = (stats["considered"].as_u64(), stats["fitting"].as_u64()) {
        options = options.child(el().grow(1.0)).child(
            text(format!("{fit} of {n} fit VRAM"))
                .font(type_::LABEL)
                .color(dim()),
        );
    }
    let mut body = col()
        .w_full()
        .gap(10.0)
        .child(options)
        .child(budget(s, data, choice));
    if let Some(parts) = choice["parts"].as_array() {
        let mut rows = col().w_full().gap(4.0);
        for part in parts {
            rows = rows.child(stage(s, part));
        }
        body = body.child(rows);
    }
    let why = choice["why"].as_str().unwrap_or("");
    if !why.is_empty() {
        body = body.child(note(why, muted()));
    }
    if data["budget"]["pressure"] == true {
        body = body.child(note(
            "High GPU load or little free memory. Check GPU usage before starting a call.",
            oklch(0.83, 0.10, 78.0),
        ));
    }
    if choice["remainingMb"].as_u64().is_some_and(|v| v < 512)
        && choice["vramEstimateMb"].as_u64().is_some_and(|v| v > 0)
    {
        body = body.child(note("Less than 512 MiB beyond the reserve. Other GPU activity could prevent this setup from loading.",oklch(0.83,0.10,78.0)));
    }
    if let Some(items) = choice["blockers"].as_array() {
        for value in items
            .iter()
            .filter_map(Value::as_str)
            .filter(|v| *v != why)
            .take(3)
        {
            body = body.child(note(value, muted()));
        }
    }
    let warning = choice["unavailable"].as_str().unwrap_or("");
    if !warning.is_empty() {
        body = body.child(note(warning, muted()));
    }
    let current = choice["selected"] == true;
    let enabled = can_apply(s, choice);
    let caption = if saving(s) {
        "Applying…"
    } else if current {
        "Already selected"
    } else if s.duplex {
        "Load model"
    } else {
        "Use next call"
    };
    let action = if enabled {
        accent_button(
            s,
            row()
                .key("ad-apply")
                .h(33.0)
                .px(13.0)
                .center()
                .radius(8.0)
                .role("button")
                .label(caption)
                .focusable(true)
                .press_on_return()
                .on_press(apply)
                .child(text(caption).font(type_::LABEL).color(base())),
            false,
            "ad-apply",
        )
    } else {
        model_action_button(s, "ad-apply", caption, false, apply)
    };
    let desc = if s.duplex {
        "Loading switches the speech model."
    } else {
        "Saves all three selections without downloading or starting models."
    };
    body.child(
        row()
            .w_full()
            .center_y()
            .gap(12.0)
            .child(
                text(desc)
                    .font(type_::LABEL)
                    .color(dim())
                    .min_w(0.0)
                    .grow(1.0)
                    .max_lines(3),
            )
            .child(action),
    )
}

pub(super) fn section(s: &State) -> El {
    let a = &s.advisor;
    let open = s.recommendations_open;
    let mut title = row().w_full().center_y().gap(8.0).child(
        col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(text("Recommended setup").font(type_::BODY).color(ink()))
            .child(
                text(if open {
                    "Compare extra VRAM and available speed tests"
                } else {
                    "Compare models for speed, voice controls and available VRAM"
                })
                .font(type_::LABEL)
                .color(dim())
                .w_full()
                .max_lines(2)
                .truncate(),
            ),
    );
    if open {
        title = title.child(model_action_button(
            s,
            "ad-refresh",
            if a.pending.is_some() {
                "Checking…"
            } else {
                "Refresh"
            },
            a.pending.is_none(),
            refresh,
        ));
    }
    title = title.child(model_action_button(
        s,
        "recommendations-toggle",
        if open { "Hide" } else { "Compare setups" },
        !saving(s),
        |st| {
            st.recommendations_open = !st.recommendations_open;
            if st.recommendations_open {
                refresh(st);
            }
        },
    ));
    let mut content = col()
        .w_full()
        .gap(12.0)
        .padding(14.0)
        .radius(10.0)
        .fill(card_bottom())
        .border(1.0, line())
        .child(title);
    if !open {
        return content;
    }
    let mut profiles = row().w_full().center_y().flex_wrap().gap(6.0);
    for (i, (key, label)) in PROFILES.iter().enumerate() {
        profiles = profiles.child(toggle(
            s,
            &format!("ad-profile-{key}"),
            label,
            a.profile == i,
            move |st| {
                st.advisor.profile = i;
                refresh(st);
            },
        ));
    }
    let count = usize::from(a.installed)
        + usize::from(a.language > 0)
        + if s.duplex {
            0
        } else {
            usize::from(a.gpu_voice) + usize::from(a.group) + usize::from(a.voice > 0)
        };
    let label = if count > 0 {
        format!("Filters ({count})")
    } else {
        "Filters".into()
    };
    content = content.child(profiles.child(el().grow(1.0)).child(toggle(
        s,
        "ad-filters",
        &label,
        a.filters,
        |st| {
            st.advisor.filters = !st.advisor.filters;
        },
    )));
    if a.filters {
        content = content.child(filters(s));
    }
    if !s.duplex && !s.preferred_model.is_empty() {
        let name = s
            .models
            .iter()
            .find(|m| m.id == s.preferred_model)
            .map(|m| &m.label)
            .unwrap_or(&s.preferred_model);
        content = content.child(
            row()
                .w_full()
                .center_y()
                .gap(8.0)
                .child(
                    text(format!("Keeping {name}"))
                        .font(type_::LABEL)
                        .color(muted())
                        .min_w(0.0)
                        .grow(1.0)
                        .max_lines(2),
                )
                .child(model_action_button(
                    s,
                    "ad-release",
                    "Unpin",
                    !saving(s),
                    |st| set_recommend_anchor(st, ""),
                )),
        );
    }
    if !a.notice.is_empty() {
        content = content.child(note(&a.notice, ink()));
    }
    if s.offline && !s.brain_ui.dev {
        return content.child(note(
            "Connect Studio to the bot for live recommendations.",
            muted(),
        ));
    }
    if !a.error.is_empty() {
        return content.child(note(&a.error, muted()));
    }
    let Some(rec) = s
        .recommend
        .as_ref()
        .filter(|r| r.pipeline == pipeline_name(s.duplex))
    else {
        return content.child(note(
            if a.pending.is_some() {
                "Checking available models and GPU memory…"
            } else {
                "No recommendation yet. Refresh to try again."
            },
            dim(),
        ));
    };
    if let Some(choice) = selected(s) {
        return content.child(choice_view(s, &rec.result, choice));
    }
    if !rec.models.is_empty() {
        content = content.child(note(&rec.models.join(" · "), ink()));
        if let Some(mb) = rec.vram_mb {
            content = content.child(metric("Additional VRAM", format!("{mb} MiB")));
        }
    }
    content = content.child(note(&rec.reason, muted()));
    if let Some(details) = rec.result["blockers"].as_array() {
        for reason in details
            .iter()
            .filter_map(Value::as_str)
            .filter(|v| *v != rec.reason)
            .take(3)
        {
            content = content.child(note(reason, dim()));
        }
    }
    content
}

// Synthetic Studio workspace for the desktop preview and layout tests.
pub(super) fn seed(s: &mut State) {
    seed_workspace(s);
    s.identity_name = "Kiku".into();
    s.tab = Tab::Models;
    s.model_task = None;
    s.duplex = false;
    s.offline = false;
    s.recommendations_open = true;
    s.vram_used_gb = 2.0;
    s.vram_reserve = 512;
    s.model_loaded = false;
    s.snap.model.clear();
    s.resident_models = json!({"models":[]});
    s.models.clear();
    s.advisor.profile = 1;
    s.preferred_model = "tts-voxcpm2".into();
    let mut parts = Vec::new();
    for (id, role, label, device, cost, active, detail) in [
        (
            "asr-nemotron35-stream",
            "asr",
            "Nemotron 3.5 ASR Streaming 0.6B · native",
            "Auto · CUDA budget",
            2350,
            false,
            "Installed · Streaming · solo",
        ),
        (
            "dialog-qwen3-0.6b-f32",
            "dialog",
            "Qwen3 0.6B FP32",
            "CPU",
            0,
            true,
            "Selected",
        ),
        (
            "tts-voxcpm2",
            "tts",
            "VoxCPM2",
            "CUDA",
            6656,
            true,
            "Selected · Voice Design · Reference audio",
        ),
        (
            "asr-parakeet-v3",
            "asr",
            "Parakeet TDT 0.6B v3",
            "CPU",
            0,
            true,
            "Selected",
        ),
        (
            "asr-parakeet-redux",
            "asr",
            "Parakeet Redux 0.6B 1.58-bit",
            "CPU",
            0,
            false,
            "Installed",
        ),
    ] {
        s.models.push(ModelRow {
            id: id.into(),
            label: label.into(),
            role: role.into(),
            component: true,
            installed: true,
            active,
            runtime_ready: Some(true),
            support: "experimental".into(),
            vram_estimate_mb: Some(cost),
            pipelines: vec!["cascade".into()],
            ..Default::default()
        });
        parts.push(json!({"id":id,"role":role,"label":label,"device":device,"extraMb":cost,"detail":detail}));
    }
    let choices:Vec<_>=[0usize,3,4].into_iter().map(|i|{
        let cost=6656+parts[i]["extraMb"].as_u64().unwrap();
        json!({"models":[parts[i]["id"],parts[1]["id"],parts[2]["id"]],"vramEstimateMb":cost,
            "remainingMb":9728-cost,"ready":true,"selected":i==3,
            "why":"No speed tests for this option. Prefers streaming, loaded models and the Nerve defaults.",
            "parts":[parts[i],parts[1],parts[2]]})
    }).collect();
    s.advisor.revision_path = path(s);
    s.recommend = parse_recommend(
        &json!({"models":choices[0]["models"],"budget":{"freeMb":10240,"reserveMb":512},
        "totalMb":12288,"stats":{"considered":3,"fitting":3},"choices":choices}),
        "cascade",
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cascade_filters_do_not_affect_duplex_models() {
        let mut s = State::default();
        seed(&mut s);
        s.advisor.group = true;
        s.advisor.gpu_voice = true;
        s.advisor.language = 2;
        s.advisor.voice = 3;
        s.advisor.installed = true;
        assert_eq!(
            path(&s),
            "/api/models/recommend?pipeline=cascade&profile=responsive&installedOnly=1&language=de&speakers=group&voiceMode=both&gpuVoiceOnly=1&preferred=tts-voxcpm2"
        );
        s.duplex = true;
        assert_eq!(
            path(&s),
            "/api/models/recommend?pipeline=semi-full-duplex&profile=responsive&installedOnly=1&language=de"
        );
    }
    #[test]
    fn first_comparison_keeps_the_gpu_voice_but_respects_unpin_and_manual_choices() {
        let mut s = State::default();
        seed(&mut s);
        s.preferred_model.clear();
        initial_voice(&mut s);
        assert_eq!(s.preferred_model, "tts-voxcpm2");
        s.preferred_model.clear();
        initial_voice(&mut s);
        assert!(s.preferred_model.is_empty());
        s.advisor.defaults_applied = false;
        s.preferred_model = "asr-parakeet-v3".into();
        initial_voice(&mut s);
        assert_eq!(s.preferred_model, "asr-parakeet-v3");
    }
    #[test]
    fn apply_requires_current_filters_and_ready_choice() {
        let mut s = State::default();
        seed(&mut s);
        assert!(can_apply(&s, selected(&s).unwrap()));
        s.advisor.choice = 1;
        assert!(!can_apply(&s, selected(&s).unwrap()));
        s.advisor.choice = 2;
        s.advisor.voice = 2;
        assert!(!can_apply(&s, selected(&s).unwrap()));
        s.advisor.voice = 0;
        assert!(!can_apply(&s, &json!({"ready":true,"unavailable":"Busy"})));
        assert!(!can_apply(&s, &json!({"ready":false})));
        s.offline = true;
        assert!(!can_apply(&s, selected(&s).unwrap()));
    }
    #[test]
    fn missing_estimate_is_distinct_from_cpu() {
        assert_eq!(gib(&Value::Null), "Unknown");
        assert_eq!(gib(&json!(0)), "0 MiB");
        assert_eq!(gib(&json!(6656)), "6.50 GiB");
    }
    #[test]
    fn compare_from_the_keyboard_in_a_narrow_tinted_workspace() {
        let mut s = State::default();
        seed(&mut s);
        s.tab = Tab::Settings;
        s.animations = false;
        let mut rt = rune::Runtime::new(s, view, (820.0, 670.0), rune::Env::new(true, 1.0));
        rt.frame(0.0);
        rt.click("tint-#BCA4FF");
        rt.frame(0.1);
        assert!(!rt.state.tint.monochrome());
        rt.update(|st, _| st.tab = Tab::Models);
        rt.frame(0.2);
        rt.frame(0.7);
        for (i, key) in ["ad-option-2", "ad-filters", "ad-voice-3", "ad-group"]
            .into_iter()
            .enumerate()
        {
            rt.update(move |_, tx| tx.focus(key, true));
            rt.frame(0.9 + i as f64);
            assert_eq!(
                rt.presented_focus_key(),
                Some(key),
                "expected focus at {key}"
            );
            rt.key(rune::KeyEvent {
                key: rune::Key::Enter,
                mods: Default::default(),
            });
            rt.frame(1.2 + i as f64);
        }
        assert_eq!(rt.state.advisor.choice, 2);
        assert_eq!(rt.state.advisor.voice, 3);
        assert!(rt.state.advisor.group);
        assert!(rt.state.advisor.filters);
    }
    #[test]
    fn filters_and_apply_are_reachable_in_the_models_view() {
        let mut s = State::default();
        seed(&mut s);
        let mut rt = rune::Runtime::new(s, view, (1120.0, 920.0), rune::Env::new(true, 1.0));
        rt.frame(0.0);
        assert!(rt.presented("ad-apply").is_some());
        assert!(rt.presented("ad-option-2").is_some());
        let [x, y, w, h] = rt.presented("ad-filters").unwrap().0;
        rt.pointer_down(x + w * 0.5, y + h * 0.5);
        rt.pointer_up(x + w * 0.5, y + h * 0.5);
        rt.frame(0.2);
        for key in [
            "ad-pin-tts",
            "ad-gpu",
            "ad-group",
            "ad-installed",
            "ad-voice-3",
        ] {
            assert!(rt.presented(key).is_some(), "{key}");
        }
    }
}
