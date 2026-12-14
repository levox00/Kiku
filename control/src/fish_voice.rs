//! Shared resource estimates for local Fish voices in Voices, Models and Test Center.
use super::*;
use serde_json::Value;
use std::sync::OnceLock;

pub(super) const DRAMA_VOICE: &str = "drama-3";
pub(super) const DRAMA_MODEL: &str = "tts-drama-3";
pub(super) const S2_VOICE: &str = "s2-pro";
pub(super) const S2_MODEL: &str = "tts-s2-pro";

// Keep the samples and older local bridges consistent with the JS roster.
fn estimate(voice: &str) -> &'static Value {
    static SOURCE: OnceLock<Value> = OnceLock::new();
    let rows = SOURCE.get_or_init(|| {
        serde_json::from_str(include_str!("../../src/models/fish-resources.json"))
            .expect("Fish model resource table")
    });
    &rows[voice]
}

pub(super) fn local_model(id: &str) -> bool {
    matches!(id, DRAMA_MODEL | S2_MODEL)
}

pub(super) fn local_voice(id: &str) -> bool {
    matches!(id, DRAMA_VOICE | S2_VOICE)
}

pub(super) fn selected_test(s: &State) -> Option<&str> {
    let chosen = s.test_choices.get("tts").map(String::as_str).or_else(|| {
        s.models
            .iter()
            .find(|m| m.active && m.role == "tts")
            .map(|m| m.id.as_str())
    });
    chosen.filter(|id| local_model(id))
}

pub(super) fn key(voice: &str) -> &'static str {
    if voice == S2_VOICE { "s2" } else { "drama" }
}

pub(super) fn name(voice: &str) -> &'static str {
    if voice == S2_VOICE {
        "Kiku Wave Pro (S2-Pro)"
    } else {
        "Kiku Echo Studio (Drama 3)"
    }
}

fn chip(title: String) -> El {
    el().px(8.0)
        .py(5.0)
        .radius(6.0)
        .fill(raised())
        .child(text(title).font(type_::LABEL).color(ink()))
}

fn hint(value: impl Into<String>) -> El {
    text(value.into()).font(type_::LABEL).color(muted()).w_full().max_lines(6)
}

fn choices(s: &State, voice: &str, option: &'static str, labels: [&str; 2]) -> El {
    let data = &s.tts_view["fishSettings"];
    let current = data[option].as_bool().unwrap_or(false);
    let mut group = row().w_full().flex_wrap().gap(6.0).key(format!("fish-{option}-choices"));
    for (index, label) in labels.into_iter().enumerate() {
        let enabled = index == 1;
        let key = format!("fish-{option}-{index}");
        let cell = el().h(30.0).px(10.0).radius(7.0).center();
        group = group.child(if enabled == current {
            cell.key(key).fill(ink()).child(text(label.to_owned()).font(type_::LABEL).color(panel()))
        } else {
            let id = voice.to_owned();
            controls::button(s, &key, cell.fill(panel()).border(1.0, line())
                .child(text(label.to_owned()).font(type_::LABEL).color(ink()))
                .on_press(move |st: &mut State| update_tts(st, serde_json::json!({
                    "action":"fish-preference", "model":id, "option":option, "enabled":enabled
                }))))
        });
    }
    group
}

fn storage_action(s: &State, choice: &'static str, letter: &str, label: &str) -> El {
    let drive = letter.to_owned();
    let key = format!("fish-storage-{choice}-{letter}");
    controls::button(s, &key, el().h(32.0).px(10.0).radius(7.0).center()
        .fill(raised()).border(1.0, line())
        .child(text(label.to_owned()).font(type_::LABEL).color(ink()))
        .on_press(move |st: &mut State| update_tts(st, serde_json::json!({
            "action":"drama-storage", "choice":choice, "letter":drive
        }))))
}

fn storage_offer(s: &State, storage: &Value) -> El {
    let mut group = col().w_full().gap(6.0).key("fish-storage-offer");
    let state = storage["state"].as_str().unwrap_or_default();
    let mut buttons = row().w_full().flex_wrap().gap(6.0);
    if state == "preparing" {
        return group.child(hint("Preparing and verifying the SSD cache. Keep Studio open. The model drive stays selected until you choose Split reads."));
    }
    if state == "checking" {
        return group.child(hint("Checking for another local SSD…"));
    }
    if let Some(offers) = storage["offers"].as_array().filter(|items| !items.is_empty()) {
        group = group.child(hint("Another SSD is available. Prepare a 20 GiB cache? Split reads may speed up Drama 3. The original weights stay in place."));
        for item in offers {
            let Some(letter) = item["letter"].as_str() else { continue; };
            let free = item["freeGiB"].as_u64().unwrap_or_default();
            group = group.child(hint(format!("{letter}: drive · {free} GiB free")));
            buttons = buttons.child(storage_action(s, "prepare", letter, &format!("Create cache on {letter}:")));
        }
        buttons = buttons.child(storage_action(s, "later", "", "Not now"));
    } else {
        if state == "failed" {
            group = group.child(hint("SSD setup did not finish. Check permissions and leave at least 22 GiB free."));
        } else if state != "dismissed" {
            group = group.child(hint("No second eligible SSD found. Leave at least 22 GiB free on a separate local SSD."));
        }
        buttons = buttons.child(storage_action(s, "scan", "", "Check SSDs"));
    }
    group.child(buttons)
}

pub(super) fn settings(s: &State, voice: &str) -> El {
    let data = &s.tts_view["fishSettings"];
    let mut group = col().w_full().gap(8.0).key("fish-settings");
    if voice == DRAMA_VOICE {
        let extra = data["ready"].as_u64().unwrap_or(0);
        let split = data["split"] == true;
        group = group.child(text("SSD offloading").key("fish-storage-title").font(type_::LABEL).color(ink()));
        if extra > 0 || split {
            group = group.child(choices(s, voice, "split", ["Model drive", "Split reads"]));
        }
        let message = if split && (extra == 0 || data["drives"] == 1) {
            "Using the model drive. Check the extra cache files and reload the voice.".to_owned()
        } else if split {
            let state = if data["drives"].is_number() { "Loaded" } else { "Selected" };
            let note = if extra == 2 { " · Experimental layout" } else { "" };
            format!("{} drives · {state} · 20 GiB extra storage{note}", extra + 1)
        } else if extra > 0 {
            let letters = data["cacheDrives"].as_array().into_iter().flatten()
                .filter_map(Value::as_str).collect::<Vec<_>>().join(" and ");
            let target = if letters.is_empty() { "the extra SSD".to_owned() } else { letters };
            format!("Model drive only. Use the prepared cache on {target} to split reads? This may speed up Drama 3. Extra storage in use · 20 GiB.")
        } else if data["prepared"].as_u64().unwrap_or(0) > 0 {
            "Model drive only. A prepared cache is missing or incomplete.".to_owned()
        } else if data["storage"].is_object() {
            "Model drive only".to_owned()
        } else {
            "Model drive only. For split reads, prepare an extra SSD with --ssd as described in VOICE-MODELS.md.".to_owned()
        };
        group = group.child(hint(message).key("fish-storage-status"));
        if data["storage"].is_object() {
            group = group.child(storage_offer(s, &data["storage"]));
        }
    }
    group = group.child(text("Shared Fish text model · Unavailable").key("fish-text-title").font(type_::LABEL).color(ink()))
        .child(hint("This voice failed the text checks. Both roles keep their own models. Sharing may save memory but delay speech. Preferences apply only to verified versions.").key("fish-text-hint"));
    for (option, title, status) in [("conversation", "Conversation", "dialogStatus"), ("brain", "Brain building", "brainStatus")] {
        group = group.child(text(title).key(format!("fish-{option}-title")).font(type_::LABEL).color(ink()))
            .child(choices(s, voice, option, ["Dedicated", "Share if verified"]))
            .child(hint(data[status].as_str().unwrap_or("Dedicated model")).key(format!("fish-{option}-status")));
    }
    group
}

pub(super) fn notice(
    area: &str,
    voice: &str,
    data: &Value,
    installed: bool,
    runtime: Option<bool>,
    external: bool,
) -> El {
    let prefix = format!("{area}-{}", key(voice));
    let defaults = estimate(voice);
    let amount = |k: &str| {
        data[k]
            .as_f64()
            .or_else(|| defaults[k].as_f64())
            .unwrap_or_default()
    };
    let gpu = amount("freeVramMiB") / 1024.0;
    let ram = amount("freeRamMiB") / 1024.0;
    let disk = amount("storageBytes") / 1_073_741_824.0;
    let storage = if installed || external {
        "on disk"
    } else {
        "download"
    };
    let metrics = row()
        .w_full()
        .flex_wrap()
        .gap(6.0)
        .child(chip(format!("{gpu:.0} GiB free VRAM")))
        .child(chip(format!("{ram:.0} GiB free RAM")))
        .child(chip(format!("{disk:.2} GiB {storage}")));
    let (placement, usage, license) = if voice == DRAMA_VOICE {
        let range = |k: &str, i: usize| {
            data[k][i]
                .as_f64()
                .or_else(|| defaults[k][i].as_f64())
                .unwrap_or_default()
        };
        (
            "SSD offload · High read load",
            format!(
                "Up to {:.1} GiB RAM cache. Estimated {:.0}–{:.0} GiB requested per {}–{} s clip. OS caching can reduce physical reads.",
                amount("cacheLimitMiB") / 1024.0,
                range("readEstimateGiB", 0),
                range("readEstimateGiB", 1),
                range("sampleDurationSec", 0),
                range("sampleDurationSec", 1)
            ),
            "Fish Audio Community License 1.0",
        )
    } else {
        (
            "RAM offload · No SSD offload",
            format!(
                "{:.0} layers in RAM. About {:.2} GiB moved to the GPU per speech frame. Weights load from disk at startup.",
                amount("offloadedLayers"),
                amount("ramWeightsMiB") / 1024.0
            ),
            "Fish Audio Research License · Commercial use requires a separate license",
        )
    };
    let mut group = col()
        .w_full()
        .gap(5.0)
        .key(format!("{prefix}-notice"))
        .child(metrics)
        .child(
            text(placement)
                .key(format!("{prefix}-placement"))
                .font(type_::LABEL)
                .color(ink())
                .w_full()
                .max_lines(3),
        )
        .child(
            text(usage)
                .font(type_::LABEL)
                .color(muted())
                .w_full()
                .max_lines(8),
        )
        .child(
            text("Experimental · Slower than playback")
                .font(type_::LABEL)
                .color(muted())
                .w_full()
                .max_lines(3),
        )
        .child(
            text(format!("Built with Fish Audio · {license}"))
                .font(micro_tok())
                .color(dim())
                .w_full()
                .max_lines(6),
        );
    let hint = if external && !installed {
        Some("Check the configured external weights or reconfigure the path. See VOICE-MODELS.md.")
    } else if runtime == Some(false) {
        Some("Set up Fish Speech with CUDA using VOICE-MODELS.md.")
    } else if !installed {
        Some("See VOICE-MODELS.md to use existing files.")
    } else {
        None
    };
    if let Some(hint) = hint {
        group = group.child(
            text(hint)
                .key(format!("{prefix}-setup"))
                .font(type_::LABEL)
                .color(muted())
                .w_full()
                .max_lines(6),
        );
    }
    group
}
