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
        "S2-Pro"
    } else {
        "Drama 3"
    }
}

fn chip(title: String) -> El {
    el().px(8.0)
        .py(5.0)
        .radius(6.0)
        .fill(raised())
        .child(text(title).font(type_::LABEL).color(ink()))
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
