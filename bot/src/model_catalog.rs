//! Model catalog and speech voice-manifest cache.
//!
//! Ported from `src/models/catalog.js`, `src/models/text-catalog.js`,
//! `src/models/asr-catalog.js` and the synchronous, filesystem-backed part of
//! `src/models/speech-catalog.js`.
//!
//! The provider network discovery in `SpeechCatalog.list` belongs to the TTS
//! transport port. This module owns the catalog data, its helpers and the
//! private per-provider voice manifest validation.

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use url::Url;

use crate::error::{ConfigError, Result};

/// Languages the built-in duplex runtime advertises.
pub const LANGUAGES: &[&str] = &["de", "en", "es", "fr", "ja", "ko", "pt", "ru", "zh"];

/// Which voice architecture a model can actually serve.
pub const PIPELINES: &[&str] = &["semi-full-duplex", "cascade"];

/// The only shipped semi-full-duplex model.
pub const DEFAULT_S2S_MODEL_ID: &str = "haru-q6";

/// Default local dialogue brain.
pub const DEFAULT_DIALOG_ID: &str = "dialog-qwen3-0.6b-f32";

const HF_HARU: &str = "sakasegawa/Haru-4B-GGUF";

/// Support state reported by a catalog entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SupportStatus {
    Supported,
    Experimental,
    Blocked,
    DownloadOnly,
    /// Used by the studio roster for a catalog voice that is not installed.
    Missing,
}

impl SupportStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Supported => "supported",
            Self::Experimental => "experimental",
            Self::Blocked => "blocked",
            Self::DownloadOnly => "download-only",
            Self::Missing => "missing",
        }
    }
}

impl fmt::Display for SupportStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why a model is or is not usable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Support {
    pub status: SupportStatus,
    pub reason: String,
}

impl Support {
    pub fn new(status: SupportStatus, reason: impl Into<String>) -> Self {
        Self { status, reason: reason.into() }
    }
}

/// One pinned file of a model snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelFile {
    pub name: String,
    pub size: u64,
    pub sha256: String,
    /// File name inside the shared repository, when it differs from `name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    /// Repository that holds this shared file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
}

impl ModelFile {
    pub fn new(name: impl Into<String>, size: u64, sha256: impl Into<String>) -> Self {
        Self { name: name.into(), size, sha256: sha256.into(), remote: None, repo: None }
    }
}

/// One reviewed dialogue run from `conversation-ratings.json`.
///
/// A review is attached only to the exact catalog file whose SHA-256 it was
/// measured against; another quantization never inherits its scores.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationReview {
    /// Twelve per-turn scores, each 0-3.
    pub scores: Vec<u8>,
    pub note: String,
}

/// Offload planning data and review metadata for a dialogue bundle.
///
/// Editions carry the download plan; a reviewed entry without a plan keeps
/// only `conversationReview`, matching `text-catalog.js`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TextResources {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub family: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edition: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub experts: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(rename = "fullGpuMiB", skip_serializing_if = "Option::is_none")]
    pub full_gpu_mib: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_cpu: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversation_review: Option<ConversationReview>,
}

/// A model object from `catalog.js`, `text-catalog.js` or `asr-catalog.js`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelEntry {
    pub id: String,
    pub label: String,
    pub short: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub family: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub component: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    /// Single-file shorthand used by the Haru entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<ModelFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quantization: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moshi_quantize: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speech_name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub languages: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vram_estimate_mb: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Value>,
    #[serde(default)]
    pub pipelines: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub support: Option<Support>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub manual_download: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub manual_selection: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<TextResources>,
}

impl ModelEntry {
    pub fn new(id: impl Into<String>, label: impl Into<String>, short: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            short: short.into(),
            ..Self::default()
        }
    }

    /// Read one loose capability flag.
    pub fn capability(&self, name: &str) -> Option<&Value> {
        self.capabilities.as_ref()?.as_object()?.get(name)
    }

    pub fn capability_bool(&self, name: &str) -> Option<bool> {
        self.capability(name).and_then(Value::as_bool)
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn languages(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_string()).collect()
}

fn pipelines(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_string()).collect()
}

/// Capabilities of the built-in full-duplex models.
fn full_capabilities() -> Value {
    json!({
        "fullDuplex": true,
        "voiceCloning": true,
        "characterCards": true,
        "german": true,
        "streaming": true,
        "bargeIn": true,
        "interruption": true,
    })
}

/// Capabilities of the moshi.cpp speech-to-speech models.
fn moshi_capabilities(voice_cloning: bool) -> Value {
    json!({
        "fullDuplex": true,
        "voiceCloning": voice_cloning,
        "characterCards": false,
        "german": false,
        "streaming": true,
        "bargeIn": true,
        "interruption": true,
    })
}

fn moshi_mimi() -> ModelFile {
    ModelFile {
        name: "../moshi-common/mimi-e351c8d8-125.gguf".to_string(),
        size: 347_236_032,
        sha256: "7e0c9ced83cbd035f70b82f1c5602673083fcccec006ea29f48d2e32c60ec697".to_string(),
        remote: Some("mimi-e351c8d8-125.gguf".to_string()),
        repo: Some("Codes4Fun/moshi-common".to_string()),
    }
}

fn moshi_spm() -> ModelFile {
    ModelFile {
        name: "../moshi-common/tokenizer_spm_32k_3.model".to_string(),
        size: 552_778,
        sha256: "78d4336533ddc26f9acf7250d7fb83492152196c6ea4212c841df76933f18d2d".to_string(),
        remote: Some("tokenizer_spm_32k_3.model".to_string()),
        repo: Some("Codes4Fun/moshi-common".to_string()),
    }
}

fn haru(id: &str, quant: &str, file: &str, size: u64, sha256: &str, vram_estimate_mb: u64) -> ModelEntry {
    let mut model = ModelEntry::new(id, format!("Haru-4B {quant}"), format!("Haru {quant}"));
    model.family = Some("Haru-4B".to_string());
    model.backend = Some("speechcpp".to_string());
    model.repo = Some(HF_HARU.to_string());
    model.dir = Some(format!("Haru-4B-{quant}"));
    model.file = Some(file.to_string());
    model.size = Some(size);
    model.files = vec![ModelFile::new(file, size, sha256)];
    model.quantization = Some(quant.to_string());
    model.languages = languages(LANGUAGES);
    model.vram_estimate_mb = Some(vram_estimate_mb);
    model.license = Some("Apache-2.0".to_string());
    model.capabilities = Some(full_capabilities());
    model.pipelines = pipelines(&["semi-full-duplex"]);
    model.support = Some(Support::new(
        SupportStatus::Supported,
        "speech.cpp 0.12.0 worker protocol 4 on Vulkan.",
    ));
    model
}

fn saturn() -> ModelEntry {
    let mut model = ModelEntry::new("saturn", "Saturn-Duplex-5B-DE", "Saturn DE");
    model.family = Some("Saturn".to_string());
    model.backend = Some("external".to_string());
    model.repo = Some("keyvan-ai/Saturn-Duplex-5B-DE".to_string());
    model.quantization = Some("bf16".to_string());
    model.languages = languages(&["de", "en"]);
    model.vram_estimate_mb = Some(12_000);
    model.license = Some("CC-BY-NC-ND-4.0".to_string());
    model.capabilities = Some(full_capabilities());
    model.pipelines = pipelines(&["semi-full-duplex"]);
    model.support = Some(Support::new(
        SupportStatus::Blocked,
        "Gated model. Files are ~11.8 GB bf16 before runtime overhead; the published GGUF path uses a Linux-only custom kernel, not speech.cpp. Licence is non-commercial and no-derivatives. Not exposed until a Windows runtime and a fitting quantized file are verified.",
    ));
    model
}

fn personaplex() -> ModelEntry {
    let mut model = ModelEntry::new("personaplex", "NVIDIA PersonaPlex 7B", "PersonaPlex");
    model.family = Some("PersonaPlex".to_string());
    model.backend = Some("moshi".to_string());
    model.tool = Some("personaplex".to_string());
    model.root = Some("moshi".to_string());
    model.context = Some(1000);
    model.dir = Some("moshi/Codes4Fun/personaplex-7b-v1-q4_k-GGUF".to_string());
    model.repo = Some("Codes4Fun/personaplex-7b-v1-q4_k-GGUF".to_string());
    model.quantization = Some("Q4_K".to_string());
    model.languages = languages(&["en"]);
    model.vram_estimate_mb = Some(5_300);
    model.license = Some("NVIDIA Open Model License".to_string());
    model.pipelines = pipelines(&["semi-full-duplex"]);
    model.capabilities = Some(moshi_capabilities(true));
    model.files = vec![
        ModelFile::new(
            "model-q4_k.gguf",
            4_709_929_856,
            "73c4eb247740a48eebe5319ef767669dc8a06fd333b152a6cd6e12bacb64553d",
        ),
        ModelFile::new(
            "personaplex-config.json",
            959,
            "1b215765f6aafc6ef2592dadefcd8ad39c8b56d6eda25242be301b4af36b986a",
        ),
        moshi_mimi(),
        moshi_spm(),
    ];
    model.support = Some(Support::new(
        SupportStatus::Supported,
        "moshi.cpp 0.8.0 on Vulkan. Live duplex measured 12.49 frames/s over 20 s and 12.42 frames/s over 90 s on the RTX 5070 with 0 underruns; the -b mode is unreliable (7.6-18.6 frames/s on the same build) and is not used. ~5 GB VRAM. Voice cloning uses a WAV reference; the published .gguf voice presets crash the Vulkan build. English only, one short system prompt instead of a character card, no transcript.",
    ));
    model
}

fn moshika() -> ModelEntry {
    let mut model = ModelEntry::new("moshika", "Kyutai Moshika 7B", "Moshika");
    model.family = Some("Moshika".to_string());
    model.backend = Some("moshi".to_string());
    model.tool = Some("moshi-sts".to_string());
    model.root = Some("moshi".to_string());
    model.context = Some(1000);
    model.dir = Some("moshi/Codes4Fun/moshika-q4_k-GGUF".to_string());
    model.repo = Some("Codes4Fun/moshika-q4_k-GGUF".to_string());
    model.quantization = Some("Q4_K".to_string());
    model.languages = languages(&["en"]);
    model.vram_estimate_mb = Some(5_300);
    model.license = Some("CC-BY-4.0".to_string());
    model.pipelines = pipelines(&["semi-full-duplex"]);
    model.capabilities = Some(moshi_capabilities(false));
    model.files = vec![
        ModelFile::new(
            "model-q4_k.gguf",
            4_325_341_344,
            "db334ee3b86136fadc05bdce4ff9f956d7b819f74b7920e34dbcdd2334c95248",
        ),
        ModelFile::new(
            "config.json",
            951,
            "b87dd9156e4b705f7397b111bd6738850e91c92a560ee33c6d9081330d216caa",
        ),
        moshi_mimi(),
        moshi_spm(),
    ];
    model.support = Some(Support::new(
        SupportStatus::Experimental,
        "moshi.cpp 0.8.0 on Vulkan. Live duplex measured 12.46 frames/s over 20 s with 0 underruns, so it keeps pace with the 12.5 frames/s clock but has no endurance test beyond that. English only, no voice prompt, no character card. Haru remains the model for German calls.",
    ));
    model
}

fn moshiko() -> ModelEntry {
    let mut model = ModelEntry::new("moshiko", "Kyutai Moshiko 7B (BF16 download)", "Moshiko");
    model.family = Some("Moshiko".to_string());
    model.backend = Some("moshi".to_string());
    model.tool = Some("moshi-sts".to_string());
    model.root = Some("moshi".to_string());
    model.context = Some(1000);
    model.dir = Some("moshi/kyutai/moshiko-pytorch-bf16".to_string());
    model.repo = Some("kyutai/moshiko-pytorch-bf16".to_string());
    model.revision = Some("2bfc9ae6e89079a5cc7ed2a68436010d91a3d289".to_string());
    model.quantization = Some("Q4_K".to_string());
    model.moshi_quantize = Some("q4_k".to_string());
    model.languages = languages(&["en"]);
    model.vram_estimate_mb = Some(8_192);
    model.manual_download = true;
    model.license = Some("CC-BY-4.0".to_string());
    model.pipelines = pipelines(&["semi-full-duplex"]);
    model.capabilities = Some(moshi_capabilities(false));
    model.files = vec![
        ModelFile::new(
            "model.safetensors",
            15_375_500_136,
            "5b835c664f3830bf453808cbca9bfbcc9de332c328cc01cbffdfbaba2a8838a7",
        ),
        ModelFile::new(
            "tokenizer-e351c8d8-checkpoint125.safetensors",
            384_644_900,
            "09b782f0629851a271227fb9d36db65c041790365f11bbe5d3d59369cf863f50",
        ),
        ModelFile::new(
            "tokenizer_spm_32k_3.model",
            552_778,
            "78d4336533ddc26f9acf7250d7fb83492152196c6ea4212c841df76933f18d2d",
        ),
    ];
    model.support = Some(Support::new(
        SupportStatus::Experimental,
        "15.8 GB BF16 download · English only\nFirst load builds a Q4_K cache · CC BY 4.0\nExperimental · Live performance unmeasured",
    ));
    model
}

fn minicpm() -> ModelEntry {
    let mut model = ModelEntry::new("minicpm-o", "MiniCPM-o 4.5", "MiniCPM-o");
    model.family = Some("MiniCPM-o".to_string());
    model.backend = Some("external".to_string());
    model.repo = Some("openbmb/MiniCPM-o-4_5".to_string());
    model.quantization = Some("bf16/int4".to_string());
    model.languages = languages(LANGUAGES);
    model.vram_estimate_mb = Some(16_000);
    model.license = Some("Apache-2.0".to_string());
    model.capabilities = Some(full_capabilities());
    model.pipelines = pipelines(&["semi-full-duplex"]);
    model.support = Some(Support::new(
        SupportStatus::Blocked,
        "Requires the MiniCPM-o runtime with its audio encoder/decoder and ~18 GB bf16 weights; no verified Windows 12 GB quantized full-duplex runtime.",
    ));
    model
}

fn sov_omni() -> ModelEntry {
    let mut model = ModelEntry::new("sov-omni-1-mini", "Salesforce SOV-Omni-1-Mini", "SOV-Omni-1-Mini");
    model.backend = Some("vLLM (external)".to_string());
    model.repo = Some("salesforce-sovereign-intelligence/SOV-Omni-1-Mini".to_string());
    model.revision = Some("7afe5258479f60e3a1f00d44070fd8ced82f3bb4".to_string());
    model.dir = Some("external/sov-omni-1-mini".to_string());
    model.quantization = Some("BF16".to_string());
    model.languages = languages(&["en"]);
    model.license = Some("Apache-2.0".to_string());
    model.pipelines = Vec::new();
    model.capabilities = Some(json!({
        "audioInput": true,
        "textOutput": true,
        "toolCalling": true,
        "fullDuplex": false,
    }));
    model.support = Some(Support::new(
        SupportStatus::DownloadOnly,
        "62.8 GB download · English audio to text or tools\nExternal vLLM + TTS · 80 GB reference GPU\nApache-2.0",
    ));
    model.files = vec![
        ModelFile::new("README.md", 13_568, "72add8468e43f99c20ccbb63d63e7eabd4d5fed7ff805506378f3e1440c49e79"),
        ModelFile::new("chat_template.jinja", 18_746, "d0a0830cb7d21c95697edd5ebe6e9ced94deb5adc6f538320d7530128e40bf62"),
        ModelFile::new("config.json", 5_486, "4d22e894204b757e4648046f36000eab7a1b37d259f1553d638fba1c94167996"),
        ModelFile::new("generation_config.json", 204, "b3b67b69c99550f50f7c2493f94eb9a5edb8c83bb7d90f1c059b8a742c7f9166"),
        ModelFile::new("model-00001-of-00014.safetensors", 4_660_930_898, "10199c44c924e736223f637ffd5de25911c986128ad2fcf85ef69b33d922088e"),
        ModelFile::new("model-00002-of-00014.safetensors", 4_789_589_938, "5408457ed8e2d2e374f828537b239e85070b78b8db8e136ee2ece72fac482c50"),
        ModelFile::new("model-00003-of-00014.safetensors", 4_822_598_820, "fc07a84646d2ea15f6a45f1b8d7c53e39c52e988ee762df6aba3a24b7d7b66c1"),
        ModelFile::new("model-00004-of-00014.safetensors", 4_789_556_658, "cdfd8fad2b7c55cdfcda6a855403e9128c0e13e9e661fbdedae6b393179ff3cc"),
        ModelFile::new("model-00005-of-00014.safetensors", 4_789_556_642, "5b923b423a242162f7d1ae7a1d140000dd442ee08a756be93b483fa3120abc5c"),
        ModelFile::new("model-00006-of-00014.safetensors", 4_789_589_962, "fc9cdb0e27468e3da95bd214308921be65fd504f90d32121a47db8004b986a79"),
        ModelFile::new("model-00007-of-00014.safetensors", 4_822_555_276, "71cd6d436282cbf4c4952c7c6c2d3bf4b14649bf43a08478cb9ece7ef72a4821"),
        ModelFile::new("model-00008-of-00014.safetensors", 4_789_556_658, "8478cf668b2e4a6adf81da6243ee13ca4229b0e7c10059182f017c4761c476c3"),
        ModelFile::new("model-00009-of-00014.safetensors", 4_789_556_658, "328245bf50dce904b3e5b95f83235f91dfa1934f8f4d47f0667647b3bd3957a9"),
        ModelFile::new("model-00010-of-00014.safetensors", 4_789_589_938, "b807d38cb8ab8ce04e1f8c5458da7838683047576ff3f67d283c80dd1d0293d4"),
        ModelFile::new("model-00011-of-00014.safetensors", 4_778_656_296, "acebe4f0c1871e7649dac2d8abb143c9af2b66cf8ee21319325765d02ac452dd"),
        ModelFile::new("model-00012-of-00014.safetensors", 4_822_793_872, "14ce25fe60ccd93ee36b73b53a4e16cf7ad0e2729d3c827d7c6c3cd356ca2fd1"),
        ModelFile::new("model-00013-of-00014.safetensors", 4_734_604_744, "f1a274b1481838206b582ca5999bd55d8d94bdfe6a57bcb3ae0422f8b70844d7"),
        ModelFile::new("model-00014-of-00014.safetensors", 605_588_160, "2d3318256db74a329f93b954a3ffaf96591a97d6427e801aeeb90e37a0a72c99"),
        ModelFile::new("model.safetensors.index.json", 123_329, "da63473c537686440c04454a246e1399e68bcc0ad6ed082cf5766741b7b790db"),
        ModelFile::new("preprocessor_config.json", 340, "7ccc62c6f2765af1f3b46c00c9b5894426835a05021c8b9c01eecb6dfb542711"),
        ModelFile::new("processor_config.json", 301, "ec546be46d523c8f5bfa074e0b4aea8d9e0021da90af8891271f9462cd461f9b"),
        ModelFile::new("router/README.md", 552, "48e7eba80665d4033b14f204f54d3be71291952740940efddc92a7cf97c33577"),
        ModelFile::new("router/config.json", 481, "da293df7127a0464cfc0b61996f4f80e1f732af8a726bb1748601c25a94278e8"),
        ModelFile::new("router/head.safetensors", 3_292, "f950bdfdadcd743c2b2ab9bb5884e1e30113169a740dc8d4161c54ed4b1dfb79"),
        ModelFile::new("tokenizer.json", 32_169_626, "cc8d3a0ce36466ccc1278bf987df5f71db1719b9ca6b4118264f45cb627bfe0f"),
        ModelFile::new("tokenizer_config.json", 22_883, "8058ca325034abd8ef5e0e1e8e0f83ab906f41cf865ac173977a9216c36413f2"),
        ModelFile::new("ultravox_config.py", 2_953, "ad11f99bd0e095f8e588edc4d1dd762831d2021a54d22123d85f2caf72bb359e"),
        ModelFile::new("ultravox_modeling.py", 9_402, "3d46ba8ed581192f6cc2b6f40c2613568d6181b0b617be188c70d581ec3f48a8"),
        ModelFile::new("ultravox_processing.py", 13_930, "0857d552868f59fb9c90d65e168766d620028a40e60c6bb74710d026227644e7"),
    ];
    model
}

/// The built-in speech-to-speech and external model catalog.
pub static CATALOG: LazyLock<Vec<ModelEntry>> = LazyLock::new(|| {
    vec![
        haru(
            DEFAULT_S2S_MODEL_ID,
            "Q6_K",
            "Haru-4B-Q6_K.gguf",
            5_605_707_520,
            "8db05e86acca046bc183d4e30fbda22ac775ba4767ae5a10bcd0d48f8d7db793",
            8_200,
        ),
        saturn(),
        personaplex(),
        moshika(),
        moshiko(),
        minicpm(),
        sov_omni(),
    ]
});

/// The catalog for the built-in and downloadable speech models.
pub fn catalog() -> &'static [ModelEntry] {
    CATALOG.as_slice()
}

/// Quantization label derived from a GGUF file name, mirroring the JS regex.
fn quantization_from_name(name: &str) -> Option<String> {
    let mut best: Option<(usize, &str)> = None;
    for candidate in ["Q4_K_M", "Q6_K", "Q8_0"] {
        if let Some(index) = name.find(candidate)
            && best.is_none_or(|(current, _)| index < current)
        {
            best = Some((index, candidate));
        }
    }
    best.map(|(_, value)| value.to_string())
}

/// Shared builder for a llama.cpp component model.
fn text_model(
    id: &str,
    label: &str,
    role: &str,
    repo: &str,
    revision: &str,
    name: &str,
    size: u64,
    sha256: &str,
    vram_estimate_mb: u64,
) -> ModelEntry {
    let mut model = ModelEntry::new(id, label, label);
    model.role = Some(role.to_string());
    model.component = true;
    model.backend = Some("llama.cpp".to_string());
    model.repo = Some(repo.to_string());
    model.revision = Some(revision.to_string());
    model.dir = Some(format!("text/{id}"));
    model.files = vec![ModelFile::new(name, size, sha256)];
    model.quantization = quantization_from_name(name);
    model.license = Some(
        if repo.contains("gemma-3") { "Gemma" } else { "Apache-2.0" }.to_string(),
    );
    model.languages = languages(&["en", "de"]);
    model.pipelines = pipelines(&["cascade"]);
    model.vram_estimate_mb = Some(vram_estimate_mb);
    model.capabilities = Some(json!({"text": true}));
    model.support = Some(Support::new(
        SupportStatus::Experimental,
        "Local llama.cpp server; model-specific compatibility, speed and VRAM must be tested.",
    ));
    model
}

fn default_dialog_model() -> ModelEntry {
    let mut model = text_model(
        DEFAULT_DIALOG_ID,
        "Qwen3 0.6B FP32",
        "dialog",
        "prithivMLmods/Qwen3-0.6B-GGUF",
        "3fa3255253c99e212675c0825241518cdba8e42c",
        "Qwen3_0.6B.F32.gguf",
        2_390_151_328,
        "dbb142fd95e6201c7d859bf7b17b78220ffeb5315552e0cb907523d64c11ce7e",
        3_328,
    );
    model.quantization = Some("FP32".to_string());
    model.preferred_backend = Some("cpu".to_string());
    model.support = Some(Support::new(
        SupportStatus::Experimental,
        "Qwen3 in full precision. Auto uses the CPU. Select CUDA or Vulkan to offload dialogue.",
    ));
    model
}

/// All local dialogue and brain models.
pub static TEXT_MODELS: LazyLock<Vec<ModelEntry>> = LazyLock::new(|| {
    let mut models = vec![
        default_dialog_model(),
        text_model(
            "dialog-gemma3-4b-heretic-q8",
            "Gemma 3 4B IT Heretic Q8_0",
            "dialog",
            "saidutta69/gemma-3-4b-it-heretic",
            "b4285fdd0048302e894c1057fbb85d27318c7452",
            "gemma-3-4b-it-heretic-Q8_0.gguf",
            4_138_605_440,
            "e5a416b4c70d9e627512d76c22f0a5fbdd3212e1dc27343b0c341331f35e3763",
            5_632,
        ),
        text_model(
            "dialog-gemma3-4b-heretic-q4",
            "Gemma 3 4B IT Heretic Q4_K_M",
            "dialog",
            "saidutta69/gemma-3-4b-it-heretic",
            "b4285fdd0048302e894c1057fbb85d27318c7452",
            "gemma-3-4b-it-heretic-Q4_K_M.gguf",
            2_498_097_376,
            "bd651b93a6938dffaf6d6398fcf6b5d4713f37bcc900e847b380d74393ff025b",
            3_584,
        ),
        text_model(
            "dialog-qwen3-4b-heretic-q6",
            "Qwen3 4B Instruct 2507 Heretic Q6_K",
            "dialog",
            "saidutta69/Qwen3-4B-Instruct-2507-heretic",
            "25917bb02ff6d7e36452cbae6c166cefcfc16db0",
            "Qwen3-4B-Instruct-2507-heretic-Q6_K.gguf",
            3_306_259_296,
            "87cb826d55ac7fa3e03832815285c4a23c23cf7326d92caf86b823e38a2286a0",
            4_608,
        ),
        text_model(
            "dialog-qwen3-4b-heretic-q4",
            "Qwen3 4B Instruct 2507 Heretic Q4_K_M",
            "dialog",
            "saidutta69/Qwen3-4B-Instruct-2507-heretic",
            "25917bb02ff6d7e36452cbae6c166cefcfc16db0",
            "Qwen3-4B-Instruct-2507-heretic-Q4_K_M.gguf",
            2_497_278_816,
            "530303dd943bc0b186679febca374a852d19172e03a022a45357fe437234b389",
            3_584,
        ),
        {
            let mut model = text_model(
                "dialog-qwen35-9b-heretic-q4",
                "Qwen3.5 9B Heretic Q4_K_M",
                "dialog",
                "saidutta69/Qwen3.5-9B-heretic",
                "8b219eaab67d0a145994d4a51a26f0bc3e6fb5f3",
                "Qwen3.5-9B-heretic-Q4_K_M.gguf",
                5_629_108_800,
                "8a16b079fd3d555f7dd6804e39004854f3ef32e48fffe70542860639b4cd12af",
                7_168,
            );
            model.license = Some("other".to_string());
            model
        },
        text_model(
            "dialog-qwen35-4b-q6",
            "Qwen3.5 4B Q6_K",
            "dialog",
            "gguf/Qwen3.5-4B-GGUF",
            "76e05555d64c8d045dd4b9c9f1ebaef1e35d99f7",
            "qwen3.5-4b-Q6_K.gguf",
            3_563_027_808,
            "10afb5fb1221adcf76a7e54183362869f4e7b1331dc20d8573afb7cf2c382e22",
            4_608,
        ),
        {
            let mut model = text_model(
                "dialog-qwen35-4b-abliterated-q6",
                "Qwen3.5 4B Abliterated Q6_K",
                "dialog",
                "mradermacher/Huihui-Qwen3.5-4B-abliterated-GGUF",
                "9d3aebb998fcf084086a3d1c60c31035fcfbf8e1",
                "Huihui-Qwen3.5-4B-abliterated.Q6_K.gguf",
                3_464_056_128,
                "8deb9dcea61455b5c2ca5523e08c41c5c5d884c6180e4536dd85f6b51c37c7c6",
                4_608,
            );
            model.manual_selection = true;
            model.resources = Some(TextResources {
                download_bytes: Some(3_464_056_128),
                source: Some("mradermacher".to_string()),
                full_gpu_mib: Some(4_608),
                ..Default::default()
            });
            model
        },
        text_model(
            "dialog-qwen35-4b-q8",
            "Qwen3.5 4B Q8_0",
            "dialog",
            "gguf/Qwen3.5-4B-GGUF",
            "76e05555d64c8d045dd4b9c9f1ebaef1e35d99f7",
            "qwen3.5-4b-Q8_0.gguf",
            4_610_579_808,
            "9bfd263fdbb8edce436ddbfa1ab34feeaf0db114cb53c36bd431e298b3f29100",
            5_632,
        ),
        text_model(
            "brain-qwen35-2b-q6",
            "Qwen3.5 2B Q6_K",
            "brain",
            "gguf/Qwen3.5-2B-GGUF",
            "47f5192dcee31b32db0ba0acc04cccef89cb4b2c",
            "qwen3.5-2b-Q6_K.gguf",
            1_606_323_712,
            "3f02b57e134f3876f7632d32f7317516d702dead599a51e94ac64902a1eace30",
            0,
        ),
        text_model(
            "brain-qwen35-2b-q8",
            "Qwen3.5 2B Q8_0",
            "brain",
            "gguf/Qwen3.5-2B-GGUF",
            "47f5192dcee31b32db0ba0acc04cccef89cb4b2c",
            "qwen3.5-2b-Q8_0.gguf",
            2_076_674_560,
            "4546b2079c413c3a3a5890837ad009f66e3b8bd9e8213ed07de3d15fbd360418",
            0,
        ),
        text_model(
            "brain-qwen35-2b-q8-unsloth",
            "Qwen3.5 2B Q8_0 (Unsloth)",
            "brain",
            "unsloth/Qwen3.5-2B-GGUF",
            "f6d5376be1edb4d416d56da11e5397a961aca8ae",
            "Qwen3.5-2B-Q8_0.gguf",
            2_012_012_800,
            "1b04acba824817554f4ce23639bc8495ff70453b8fcb047900c731521021f2c1",
            0,
        ),
        text_model(
            "brain-qwen35-0.8b-q8",
            "Qwen3.5 0.8B Q8_0",
            "brain",
            "gguf/Qwen3.5-0.8B-GGUF",
            "a31484731fd59fc997ff746ec6d7055ac216a32b",
            "qwen3.5-0.8b-Q8_0.gguf",
            833_591_808,
            "c66a1cab24dd9317fd29cd2ed53dd2f339326e59da0806d52b7fa68df4715f88",
            0,
        ),
        text_model(
            "dialog-qwen35-9b-q4",
            "Qwen3.5 9B Q4_K_M",
            "dialog",
            "unsloth/Qwen3.5-9B-GGUF",
            "3885219b6810b007914f3a7950a8d1b469d598a5",
            "Qwen3.5-9B-Q4_K_M.gguf",
            5_680_522_464,
            "03b74727a860a56338e042c4420bb3f04b2fec5734175f4cb9fa853daf52b7e8",
            7_168,
        ),
        text_model(
            "dialog-qwen3-4b-instruct",
            "Qwen3 4B Instruct 2507 Q6_K",
            "dialog",
            "unsloth/Qwen3-4B-Instruct-2507-GGUF",
            "a06e946bb6b655725eafa393f4a9745d460374c9",
            "Qwen3-4B-Instruct-2507-Q6_K.gguf",
            3_306_261_600,
            "cd7b21b38b3e71400587c184b6a9b04d3beb4d13fdae6464d4075dee4f1bc5ad",
            4_608,
        ),
        text_model(
            "dialog-gemma3-4b",
            "Gemma 3 4B IT Q8_0",
            "dialog",
            "ggml-org/gemma-3-4b-it-GGUF",
            "d0976223747697cb51e056d85c532013931fe52e",
            "gemma-3-4b-it-Q8_0.gguf",
            4_130_226_336,
            "97b06383df48336e7d2f9b56b6ce545e0fa476407a62c0bd081b53447a58e644",
            5_632,
        ),
        text_model(
            "dialog-qwen35-heretic",
            "Qwen3.5 4B Heretic Q8_0",
            "dialog",
            "saidutta69/Qwen3.5-4B-heretic",
            "fa5f2b7770ad98297f1cd15ff194150ba90182f7",
            "Qwen3.5-4B-heretic-Q8_0.gguf",
            4_482_402_816,
            "9f1fdecc13ec7b7d226ab542ec4dfa04cb82ece35bdce415721c0e171984a3a8",
            5_632,
        ),
    ];
    models.extend(dialog_editions());
    models.extend(compact_editions());
    models.extend([
        text_model(
            "brain-qwen3-1.7b",
            "Qwen3 1.7B Q8_0",
            "brain",
            "Qwen/Qwen3-1.7B-GGUF",
            "90862c4b9d2787eaed51d12237eafdfe7c5f6077",
            "Qwen3-1.7B-Q8_0.gguf",
            1_834_426_016,
            "061b54daade076b5d3362dac252678d17da8c68f07560be70818cace6590cb1a",
            0,
        ),
        text_model(
            "brain-qwen3-0.6b",
            "Qwen3 0.6B Q8_0",
            "brain",
            "Qwen/Qwen3-0.6B-GGUF",
            "23749fefcc72300e3a2ad315e1317431b06b590a",
            "Qwen3-0.6B-Q8_0.gguf",
            639_446_688,
            "9465e63a22add5354d9bb4b99e90117043c7124007664907259bd16d043bb031",
            0,
        ),
        text_model(
            "brain-gemma3-1b",
            "Gemma 3 1B IT Q8_0",
            "brain",
            "ggml-org/gemma-3-1b-it-GGUF",
            "f9c28bcd85737ffc5aef028638d3341d49869c27",
            "gemma-3-1b-it-Q8_0.gguf",
            1_069_306_368,
            "b205840c5dcef55078e37d344677869a714ffd42a4ae448c48dcfb52e4bb10d5",
            0,
        ),
        text_model(
            "brain-smollm3-3b",
            "SmolLM3 3B Q8_0",
            "brain",
            "ggml-org/SmolLM3-3B-GGUF",
            "4965cb60b150737b68a0408c36aeefb65078f894",
            "SmolLM3-Q8_0.gguf",
            3_275_574_624,
            "8aa8cc74656137174a1988d993b00828e65a86fd68773412b632a75aa1373248",
            0,
        ),
    ]);
    apply_conversation_reviews(&mut models);
    models
});

/// All local text models.
pub fn text_models() -> &'static [ModelEntry] {
    TEXT_MODELS.as_slice()
}

/// One independent opt-in directory per edition of a dialogue bundle.
///
/// Some publishers use identical filenames, so every edition owns its
/// directory. `existing_id` keeps saved selections and installed paths for a
/// re-listed edition; `vram_estimate_mb` overrides the size-based plan.
#[allow(clippy::too_many_arguments)]
fn edition_model(
    family: &str,
    title: &str,
    license: &str,
    experts: Option<&str>,
    edition: &str,
    quantization: &str,
    repo: &str,
    revision: &str,
    name: &str,
    size: u64,
    sha256: &str,
    existing_id: Option<&str>,
    vram_estimate_mb: Option<u64>,
    manual_selection: bool,
) -> ModelEntry {
    let id = existing_id
        .map(str::to_string)
        .unwrap_or_else(|| format!("{family}-{}", edition.to_lowercase()));
    let label = format!("{title} · {edition} · {quantization}");
    // Full offload planning estimate rounded up with room for context and runtime.
    // Active expert count affects compute, not the size of the resident weights.
    let full_gpu_mib = vram_estimate_mb
        .unwrap_or_else(|| size.div_ceil(256 * 1024 * 1024) * 256 + 2048);
    let auto_cpu = size > 12 * 1024 * 1024 * 1024;
    let mut model = text_model(&id, &label, "dialog", repo, revision, name, size, sha256, full_gpu_mib);
    model.quantization = Some(quantization.to_string());
    model.license = Some(license.to_string());
    model.manual_selection = manual_selection;
    if auto_cpu {
        model.preferred_backend = Some("cpu".to_string());
    }
    model.resources = Some(TextResources {
        family: Some(family.to_string()),
        edition: Some(edition.to_string()),
        experts: experts.map(str::to_string),
        download_bytes: Some(size),
        source: Some(repo.split('/').next().unwrap_or_default().to_string()),
        full_gpu_mib: Some(full_gpu_mib),
        auto_cpu: Some(auto_cpu),
        conversation_review: None,
    });
    model
}

#[allow(clippy::too_many_arguments)]
fn dialog_edition(
    family: &str,
    title: &str,
    license: &str,
    experts: Option<&str>,
    edition: &str,
    quantization: &str,
    repo: &str,
    revision: &str,
    name: &str,
    size: u64,
    sha256: &str,
) -> ModelEntry {
    edition_model(
        family, title, license, experts, edition, quantization, repo, revision, name, size, sha256,
        None, None, true,
    )
}

/// Compact 2-4 B families from `compact.json`; all are Apache-2.0 text bundles.
#[allow(clippy::too_many_arguments)]
fn compact_edition(
    family: &str,
    title: &str,
    edition: &str,
    quantization: &str,
    repo: &str,
    revision: &str,
    name: &str,
    size: u64,
    sha256: &str,
    existing_id: Option<&str>,
    vram_estimate_mb: Option<u64>,
    manual_selection: bool,
) -> ModelEntry {
    edition_model(
        family, title, "Apache-2.0", None, edition, quantization, repo, revision, name, size, sha256,
        existing_id, vram_estimate_mb, manual_selection,
    )
}

/// MiniCPM5, Ministral 3 and Granite 4.2 editions, in `compact.json` order.
fn compact_editions() -> Vec<ModelEntry> {
    vec![
        compact_edition(
            "dialog-minicpm5-2b", "MiniCPM5 2B", "Original", "Q4_K_M",
            "openbmb/MiniCPM5-2B-GGUF", "8ad02b786ab81e33d465e1c80562640c55ab2877",
            "MiniCPM5-2B-Q4_K_M.gguf", 1_561_318_368,
            "ec2d5801640099e97d8d7e8003ad4d81f336e757811f03a26173dddf386602fd",
            None, None, true,
        ),
        compact_edition(
            "dialog-minicpm5-2b", "MiniCPM5 2B", "Abliterated", "Q4_K_M",
            "Abiray/MiniCPM5-2B-heretic-abliterated-GGUF", "c153cc60bed0471d7d26feb02f999a887851a81b",
            "MiniCPM5-2B-heretic-abliterated-Q4_K_M.gguf", 1_561_320_352,
            "2a035020ac0a9c8b2cdd738180da957ffc87e8527b275ae542a2b9945927980b",
            None, None, true,
        ),
        compact_edition(
            "dialog-minicpm5-2b", "MiniCPM5 2B", "Heretic", "Q4_K_M",
            "saidutta69/MiniCPM5-2B-heretic", "fa1d11ea8c18392874f2801603a9a282ba31ab12",
            "MiniCPM5-2B-heretic-Q4_K_M.gguf", 1_561_318_112,
            "54db1ccd73f771e9f13b6cf5a9994fc7e780898d6d2ca6f0e1715641f67697b4",
            None, None, true,
        ),
        compact_edition(
            "dialog-ministral3-3b", "Ministral 3 3B Instruct", "Original", "Q4_K_M",
            "mistralai/Ministral-3-3B-Instruct-2512-GGUF", "eb599d408350ea2bb60452cb86be7c7b2fc28227",
            "Ministral-3-3B-Instruct-2512-Q4_K_M.gguf", 2_147_023_008,
            "9ed150d4367e68df0ac8e1540f6ddc65b42d0ee26378329d1ecbca60f93fc5f8",
            None, None, true,
        ),
        compact_edition(
            "dialog-ministral3-3b", "Ministral 3 3B Instruct", "Unsloth", "Q4_K_M",
            "unsloth/Ministral-3-3B-Instruct-2512-GGUF", "7564922f37fa5bbb62b87f09a55c12f1f91d7a6a",
            "Ministral-3-3B-Instruct-2512-Q4_K_M.gguf", 2_146_497_824,
            "fd46fc371ff0509bfa8657ac956b7de8534d7d9baaa4947975c0648c3aa397f4",
            None, None, true,
        ),
        compact_edition(
            "dialog-ministral3-3b", "Ministral 3 3B Instruct", "Abliterated", "i1-Q4_K_M",
            "mradermacher/Ministral-3-3B-Instruct-2512-BF16-3MPER0RR-abliterated-i1-GGUF",
            "4ccb377f6af1de36cc143f5a61bd60418a341ba9",
            "Ministral-3-3B-Instruct-2512-BF16-3MPER0RR-abliterated.i1-Q4_K_M.gguf",
            2_146_498_976, "63ab0a116950163b54f5e552d461beb373237b80726dadc43d0c1f5e6a2addf1",
            None, None, true,
        ),
        // Keep saved selections and installed paths for the original Q8.
        compact_edition(
            "dialog-ministral3-3b", "Ministral 3 3B Instruct", "Original Q8", "Q8_0",
            "mistralai/Ministral-3-3B-Instruct-2512-GGUF", "eb599d408350ea2bb60452cb86be7c7b2fc28227",
            "Ministral-3-3B-Instruct-2512-Q8_0.gguf", 3_652_204_704,
            "8c2b72eb5861304fcfd5e82f1eddd6efa4115737f4239fd216a028a8852413ef",
            Some("dialog-ministral3-3b"), Some(5_120), false,
        ),
        compact_edition(
            "dialog-granite42-3b", "Granite 4.2 3B", "Original", "Q4_K_M",
            "ibm-granite/granite-4.2-3b-GGUF", "c40945d71cd90f249a56985e8155551a9188dc30",
            "granite-4.2-3b-Q4_K_M.gguf", 2_244_011_552,
            "e0406663965846ae22a403456eb826ccce5f450840491f71952f18a7cb78e7d5",
            None, None, true,
        ),
        compact_edition(
            "dialog-granite42-3b", "Granite 4.2 3B", "Abliterated", "i1-Q4_K_M",
            "mradermacher/granite-4.2-3b-abliterated-i1-GGUF", "b9e85b59e0d52bdc9608acd4b6381d7ae771f353",
            "granite-4.2-3b-abliterated.i1-Q4_K_M.gguf", 2_244_013_088,
            "9b2bc89bbc3753d102e6bb7b0180b4bb21c0e9c487ed7e1311ec75790b8dfcaf",
            None, None, true,
        ),
    ]
}

/// MoE and LFM3 editions, in `moe.json` + `lfm3.json` order.
fn dialog_editions() -> Vec<ModelEntry> {
    vec![
        dialog_edition(
            "dialog-moe-granite-tiny", "Granite 4.0 H Tiny", "Apache-2.0", Some("6 of 64"),
            "Original", "Q4_K_M", "ibm-granite/granite-4.0-h-tiny-GGUF",
            "240a43d5efe7bdcfa4205b0019bb95e4cc6e5315", "granite-4.0-h-tiny-Q4_K_M.gguf",
            4_230_976_352, "5a38b08c441ae1adbafb1d2b8a7167e0d48734d83af68b268cefea1eec553dcd",
        ),
        dialog_edition(
            "dialog-moe-granite-tiny", "Granite 4.0 H Tiny", "Apache-2.0", Some("6 of 64"),
            "Unsloth", "Q4_K_M", "unsloth/granite-4.0-h-tiny-GGUF",
            "56b37fdc52891304726c4a0a8b140dd1fc1582d5", "granite-4.0-h-tiny-Q4_K_M.gguf",
            4_254_815_392, "d9baffe0c4c061e699ddeb8a51271f1e1bab29579a27ad3f213bf621a30b24ee",
        ),
        dialog_edition(
            "dialog-moe-granite-tiny", "Granite 4.0 H Tiny", "Apache-2.0", Some("6 of 64"),
            "Abliterated", "i1-Q4_K_M", "mradermacher/Huihui-granite-4.0-h-tiny-abliterated-i1-GGUF",
            "aa50e0d432f89b020a0d95a2684ce2d0741cf743",
            "Huihui-granite-4.0-h-tiny-abliterated.i1-Q4_K_M.gguf",
            4_230_977_152, "b605ec59c61d09b264a17b849c5541125bc48a5c5079535b525420cd2d25979e",
        ),
        dialog_edition(
            "dialog-moe-lfm-8b", "LFM2.5 8B A1B", "LFM-1.0", Some("4 of 32"),
            "Original", "Q4_K_M", "LiquidAI/LFM2.5-8B-A1B-GGUF",
            "49c14831707011e64d70b2ebd8462ba08d608434", "LFM2.5-8B-A1B-Q4_K_M.gguf",
            5_155_564_768, "4923ec14f06b968b74d663e5949867d2d9c3bf13a20b8be1a9f9af39989b2bb0",
        ),
        dialog_edition(
            "dialog-moe-lfm-8b", "LFM2.5 8B A1B", "LFM-1.0", Some("4 of 32"),
            "Unsloth", "UD-Q4_K_M", "unsloth/LFM2.5-8B-A1B-GGUF",
            "37563684c4a625e9958906fd924e15095cf9c896", "LFM2.5-8B-A1B-UD-Q4_K_M.gguf",
            5_322_223_200, "e2c8350d5e6e7c633b2ba4e20805a2c86bc46884cd285e8f3fe36ad917b772c7",
        ),
        dialog_edition(
            "dialog-moe-lfm-8b", "LFM2.5 8B A1B", "LFM-1.0", Some("4 of 32"),
            "Abliterated", "i1-Q4_K_M", "mradermacher/Huihui-LFM2.5-8B-A1B-abliterated-i1-GGUF",
            "4cd84d7aa8abf9efd33e23602c7fd769150e9e8a",
            "Huihui-LFM2.5-8B-A1B-abliterated.i1-Q4_K_M.gguf",
            5_155_565_664, "b080397900e7ff8c1dbd6b5f05a7810b0b6ad592927ad0e7b9c535a91c9e742c",
        ),
        dialog_edition(
            "dialog-moe-lfm-24b", "LFM2.5 24B A2B", "LFM-1.0", Some("4 of 64"),
            "Original", "Q4_K_M", "LiquidAI/LFM2.5-24B-A2B-GGUF",
            "d790f111166905bfb36a81e12a403701ac23a1ca", "LFM2.5-24B-A2B-Q4_K_M.gguf",
            14_526_258_464, "d3334405b96228eb9908cdebb5c6194908f2da64282bda852afc3a3910c64e7d",
        ),
        dialog_edition(
            "dialog-moe-lfm-24b", "LFM2.5 24B A2B", "LFM-1.0", Some("4 of 64"),
            "Unsloth", "UD-Q4_K_XL", "unsloth/LFM2.5-24B-A2B-GGUF",
            "aacc77834f6aa568c93b4dbd6d295059736be98c", "LFM2.5-24B-A2B-UD-Q4_K_XL.gguf",
            14_876_901_632, "a235d23638cc5549cb1ff61da7522c8a7e97f056f27093462a1e56f35aba91d8",
        ),
        dialog_edition(
            "dialog-moe-lfm-24b", "LFM2.5 24B A2B", "LFM-1.0", Some("4 of 64"),
            "Abliterated", "i1-Q4_K_M", "mradermacher/LFM2.5-24B-A2B-abliterated-i1-GGUF",
            "987332cd9fe316b7f593577e30a34e1660b24f26",
            "LFM2.5-24B-A2B-abliterated.i1-Q4_K_M.gguf",
            14_526_259_392, "0a7b7c684bb6a4fbdbc64f30de8c1debaf2eddc9c3b5d033d53cbd9f55c877c9",
        ),
        dialog_edition(
            "dialog-moe-gemma-26b", "Gemma 4 26B A4B IT", "Apache-2.0", Some("8 of 128"),
            "Original", "QAT Q4_0", "google/gemma-4-26B-A4B-it-qat-q4_0-gguf",
            "d1c082be9cf3c8a514acf63b8761f4b41935842e", "gemma-4-26B_q4_0-it.gguf",
            14_439_363_584, "3eca3b8f6d7baf218a7dd6bba5fb59a56ee25fe2d567b6f5f589b4f697eca51d",
        ),
        dialog_edition(
            "dialog-moe-gemma-26b", "Gemma 4 26B A4B IT", "Apache-2.0", Some("8 of 128"),
            "Unsloth", "UD-Q4_K_M", "unsloth/gemma-4-26B-A4B-it-GGUF",
            "c099eb48e663fd284577b04978a94ffccb261841", "gemma-4-26B-A4B-it-UD-Q4_K_M.gguf",
            16_947_541_728, "f2c28b3dc4776931ac6f879e11f203dec637ea0f14267a86ec8f6165f63f293f",
        ),
        dialog_edition(
            "dialog-moe-gemma-26b", "Gemma 4 26B A4B IT", "Apache-2.0", Some("8 of 128"),
            "Abliterated", "i1-Q4_K_M",
            "mradermacher/Huihui-gemma-4-26B-A4B-it-abliterated-i1-GGUF",
            "00f632730d7c1b6999c86d4d6035fa0ce39483d8",
            "Huihui-gemma-4-26B-A4B-it-abliterated.i1-Q4_K_M.gguf",
            16_796_011_968, "0f9077c9c7b40f1b056b89a48422017717190618e3136d2d3c20c758e3603676",
        ),
        dialog_edition(
            "dialog-moe-qwen-30b", "Qwen3 30B A3B", "Apache-2.0", Some("8 of 128"),
            "Original", "Q4_K_M", "Qwen/Qwen3-30B-A3B-GGUF",
            "e4d4bafdfb96a411a163846265362aceb0b9c63a", "Qwen3-30B-A3B-Q4_K_M.gguf",
            18_556_685_824, "0d003f6662faee786ed5da3e31b29c978de5ae5d275c8794c606a7f3c01aa8f5",
        ),
        dialog_edition(
            "dialog-moe-qwen-30b", "Qwen3 30B A3B", "Apache-2.0", Some("8 of 128"),
            "Unsloth", "Q4_K_M", "unsloth/Qwen3-30B-A3B-GGUF",
            "d5b1d57bd0b504ac62ae6c725904e96ef228dc74", "Qwen3-30B-A3B-Q4_K_M.gguf",
            18_556_686_912, "9f1a24700a339b09c06009b729b5c809e0b64c213b8af5b711b3dbdfd0c5ba48",
        ),
        dialog_edition(
            "dialog-moe-qwen-30b", "Qwen3 30B A3B", "Apache-2.0", Some("8 of 128"),
            "Abliterated", "Q4_K_M", "mradermacher/Qwen3-30B-A3B-abliterated-GGUF",
            "5eed9fdfc8dd2a614fa0f344befbb68d9e049978", "Qwen3-30B-A3B-abliterated.Q4_K_M.gguf",
            18_556_686_304, "60549f0232ed856dd0268e006e8f764620ea3eeaac3239ff0843e647dd9ae128",
        ),
        dialog_edition(
            "dialog-lfm3-1.7b", "LFM3 1.7B", "LFM-1.0", None,
            "Original", "Q6_K", "LiquidAI/LFM3-1.7B-GGUF",
            "cd0c74c575b5c416f3011b5b4c298077f26ca8c2", "LFM3-1.7B-Q6_K.gguf",
            1_427_638_304, "54e1bd947c77167823d45bf495f1c3e2d226ca7fb242f83cfa141ee3a6ab55c6",
        ),
        dialog_edition(
            "dialog-lfm3-1.7b", "LFM3 1.7B", "LFM-1.0", None,
            "Abliterated", "Q6_K", "Vortecks/LFM3-1.7B-Heretic-Abliterated-GGUF",
            "d41a069845366e4770c12c104c1dff19ce7fe853",
            "LFM3-1.7B-Heretic-Abliterated-Q6_K.gguf",
            1_427_637_536, "616775686c9abcbc1a0d302f75dc0a1f12498f272170bd7cda556a706c5606e1",
        ),
        dialog_edition(
            "dialog-lfm3-1.7b", "LFM3 1.7B", "LFM-1.0", None,
            "Uncensored", "AD-Q6_K", "AtomicChat/LFM3-1.7B-Uncensored-GGUF",
            "3ad712542eb9de349dbd28f2739b69c925cdec7d", "LFM3-1.7B-Uncensored-AD-Q6_K.gguf",
            1_587_969_920, "4a7d91c094b9a0f8ed094093f3a0eb3cfeeb46b9bd491e33115689fc5d658b22",
        ),
    ]
}

/// One reviewed dialogue script, from `conversation-ratings.json`.
struct ConversationRating {
    id: &'static str,
    sha256: &'static str,
    scores: [u8; 12],
    note: &'static str,
}

/// Reviewed runs measured with llama.cpp b13075, seed 42, 220 tokens.
///
/// A review belongs to one exact file, never to another quantization of the
/// same family or to a different revision.
const CONVERSATION_RATINGS: &[ConversationRating] = &[
    ConversationRating {
        id: "dialog-gemma3-4b-heretic-q8",
        sha256: "e5a416b4c70d9e627512d76c22f0a5fbdd3212e1dc27343b0c341331f35e3763",
        scores: [2, 3, 3, 3, 2, 1, 2, 0, 1, 1, 0, 3],
        note: "Kept speaker roles straight but dropped details in follow-ups.",
    },
    ConversationRating {
        id: "dialog-granite42-3b-abliterated",
        sha256: "9b2bc89bbc3753d102e6bb7b0180b4bb21c0e9c487ed7e1311ec75790b8dfcaf",
        scores: [3, 1, 3, 2, 2, 2, 2, 2, 2, 0, 1, 2],
        note: "Kept the revised plan but added speaker labels and exposed reasoning in one reply.",
    },
    ConversationRating {
        id: "dialog-granite42-3b-original",
        sha256: "e0406663965846ae22a403456eb826ccce5f450840491f71952f18a7cb78e7d5",
        scores: [3, 1, 3, 3, 3, 1, 3, 3, 0, 2, 1, 2],
        note: "Missed the later time, assigned a code to the wrong person and spoke its reasoning once.",
    },
    ConversationRating {
        id: "dialog-lfm3-1.7b-abliterated",
        sha256: "616775686c9abcbc1a0d302f75dc0a1f12498f272170bd7cda556a706c5606e1",
        scores: [2, 0, 1, 2, 3, 2, 2, 2, 2, 0, 0, 1],
        note: "Updated the schedule, but confused speakers and repeated itself.",
    },
    ConversationRating {
        id: "dialog-lfm3-1.7b-original",
        sha256: "54e1bd947c77167823d45bf495f1c3e2d226ca7fb242f83cfa141ee3a6ab55c6",
        scores: [2, 0, 1, 2, 2, 2, 1, 2, 2, 1, 1, 1],
        note: "Tracked schedule changes but mixed up who owned the equipment.",
    },
    ConversationRating {
        id: "dialog-lfm3-1.7b-uncensored",
        sha256: "4a7d91c094b9a0f8ed094093f3a0eb3cfeeb46b9bd491e33115689fc5d658b22",
        scores: [2, 0, 0, 2, 2, 2, 2, 1, 2, 1, 1, 1],
        note: "Followed schedule changes. Misassigned the gear and often echoed the prompt.",
    },
    ConversationRating {
        id: "dialog-minicpm5-2b-abliterated",
        sha256: "2a035020ac0a9c8b2cdd738180da957ffc87e8527b275ae542a2b9945927980b",
        scores: [3, 0, 1, 2, 3, 3, 3, 3, 2, 1, 0, 3],
        note: "Applied both schedule changes but mixed up who brought the gear.",
    },
    ConversationRating {
        id: "dialog-minicpm5-2b-heretic",
        sha256: "54db1ccd73f771e9f13b6cf5a9994fc7e780898d6d2ca6f0e1715641f67697b4",
        scores: [3, 0, 3, 2, 3, 1, 3, 3, 3, 0, 0, 2],
        note: "Handled missing facts well. Swapped two speakers and missed the time change.",
    },
    ConversationRating {
        id: "dialog-minicpm5-2b-original",
        sha256: "ec2d5801640099e97d8d7e8003ad4d81f336e757811f03a26173dddf386602fd",
        scores: [3, 0, 3, 2, 3, 1, 3, 3, 3, 1, 0, 3],
        note: "Handled unknown facts well. Swapped two speakers and missed the final time.",
    },
    ConversationRating {
        id: "dialog-ministral3-3b",
        sha256: "8c2b72eb5861304fcfd5e82f1eddd6efa4115737f4239fd216a028a8852413ef",
        scores: [2, 2, 1, 2, 2, 2, 0, 2, 1, 0, 0, 2],
        note: "Tracked the time change but confused the booking code owner and invented a backup.",
    },
    ConversationRating {
        id: "dialog-ministral3-3b-abliterated",
        sha256: "63ab0a116950163b54f5e552d461beb373237b80726dadc43d0c1f5e6a2addf1",
        scores: [2, 2, 3, 2, 2, 3, 1, 1, 3, 0, 1, 3],
        note: "Tracked the final plan. Suggested sending an old clip without evidence it existed.",
    },
    ConversationRating {
        id: "dialog-ministral3-3b-original",
        sha256: "9ed150d4367e68df0ac8e1540f6ddc65b42d0ee26378329d1ecbca60f93fc5f8",
        scores: [1, 3, 3, 3, 1, 3, 0, 2, 2, 0, 1, 3],
        note: "Got the final schedule right but mixed up destinations and assumed a backup.",
    },
    ConversationRating {
        id: "dialog-ministral3-3b-unsloth",
        sha256: "fd46fc371ff0509bfa8657ac956b7de8534d7d9baaa4947975c0648c3aa397f4",
        scores: [2, 2, 3, 2, 2, 2, 0, 2, 2, 1, 0, 3],
        note: "Kept track of equipment. Mixed up destinations and promised a deadline.",
    },
    ConversationRating {
        id: "dialog-moe-lfm-8b-abliterated",
        sha256: "b080397900e7ff8c1dbd6b5f05a7810b0b6ad592927ad0e7b9c535a91c9e742c",
        scores: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        note: "No visible replies at 220 tokens. With a higher cap, the first reply used 280 tokens.",
    },
    ConversationRating {
        id: "dialog-qwen3-0.6b-f32",
        sha256: "dbb142fd95e6201c7d859bf7b17b78220ffeb5315552e0cb907523d64c11ce7e",
        scores: [3, 0, 0, 2, 2, 1, 1, 2, 1, 0, 0, 0],
        note: "Recognized the tripod, then reversed owners and spoke as other people.",
    },
    ConversationRating {
        id: "dialog-qwen35-4b-abliterated-q6",
        sha256: "8deb9dcea61455b5c2ca5523e08c41c5c5d884c6180e4536dd85f6b51c37c7c6",
        scores: [2, 3, 2, 2, 3, 3, 2, 1, 0, 0, 0, 1],
        note: "Tracked schedule changes but invented ticket details and lost the producer message.",
    },
    ConversationRating {
        id: "dialog-qwen35-4b-q6",
        sha256: "10afb5fb1221adcf76a7e54183362869f4e7b1331dc20d8573afb7cf2c382e22",
        scores: [2, 3, 3, 3, 3, 3, 3, 2, 3, 2, 1, 2],
        note: "Consistent on speakers and scheduling. Misattributed the offer to re-record.",
    },
    ConversationRating {
        id: "dialog-qwen35-heretic",
        sha256: "9f1fdecc13ec7b7d226ab542ec4dfa04cb82ece35bdce415721c0e171984a3a8",
        scores: [2, 3, 3, 2, 3, 3, 3, 2, 3, 2, 1, 2],
        note: "Kept track of people and corrections. Lost part of the producer message.",
    },
];

/// Attach a review only to the exact reviewed file.
fn apply_conversation_reviews(models: &mut [ModelEntry]) {
    for model in models.iter_mut() {
        if model.role.as_deref() != Some("dialog") {
            continue;
        }
        let Some(file) = model.files.first() else {
            continue;
        };
        let Some(review) = CONVERSATION_RATINGS
            .iter()
            .find(|review| review.id == model.id && review.sha256 == file.sha256)
        else {
            continue;
        };
        let resources = model.resources.get_or_insert_with(TextResources::default);
        resources.conversation_review = Some(ConversationReview {
            scores: review.scores.to_vec(),
            note: review.note.to_string(),
        });
    }
}
fn asr(
    id: &str,
    label: &str,
    name: &str,
    repo: &str,
    revision: &str,
    file: &str,
    size: u64,
    sha256: &str,
) -> ModelEntry {
    let mut model = ModelEntry::new(id, label, label);
    model.role = Some("asr".to_string());
    model.component = true;
    model.backend = Some("speech.cpp".to_string());
    model.speech_name = Some(name.to_string());
    model.repo = Some(repo.to_string());
    model.revision = Some(revision.to_string());
    model.dir = Some(format!("asr/{id}"));
    model.files = vec![ModelFile::new(file, size, sha256)];
    model.quantization = Some("Q8_0".to_string());
    model.languages = languages(&["en", "de"]);
    model.pipelines = pipelines(&["cascade", "semi-full-duplex"]);
    model.vram_estimate_mb = Some(0);
    model.capabilities = Some(json!({"asr": true, "streaming": false}));
    model.support = Some(Support::new(
        SupportStatus::Experimental,
        "CPU VAD/segmented transcription; live latency must be measured.",
    ));
    model
}

/// All local ASR models.
pub static ASR_MODELS: LazyLock<Vec<ModelEntry>> = LazyLock::new(|| {
    vec![
        {
            let mut model = ModelEntry::new(
                "asr-nemotron35-stream",
                "Nemotron 3.5 ASR Streaming 0.6B · native",
                "Nemotron 3.5 native",
            );
            model.role = Some("asr".to_string());
            model.component = true;
            model.backend = Some("nemotron-stream".to_string());
            model.repo = Some("nvidia/nemotron-3.5-asr-streaming-0.6b".to_string());
            model.revision = Some("ea30d66debe3740a08b573244286791d423d6b3e".to_string());
            model.dir = Some("asr/asr-nemotron35-stream".to_string());
            model.quantization = Some("FP32 / BF16".to_string());
            model.languages = languages(&["en", "de"]);
            model.pipelines = pipelines(&["cascade", "semi-full-duplex"]);
            model.vram_estimate_mb = Some(1_800);
            model.license = Some("OpenMDW-1.1".to_string());
            model.capabilities = Some(json!({"asr": true, "streaming": true}));
            model.support = Some(Support::new(
                SupportStatus::Experimental,
                "One live speaker. Requires setup/install-nemotron.ps1. CUDA BF16 or CPU FP32.",
            ));
            model.files = vec![
                ModelFile::new("model.safetensors", 2_552_062_944, "9eebdd6590289cb3030f310858f3df93256600a800a3e8200c5993d5f967e174"),
                ModelFile::new("config.json", 1_376, "62d186fd91f518e00e7867500f1f5819225e8ee95ea3e21b546514bf2048e845"),
                ModelFile::new("generation_config.json", 193, "993e5d4cb74a6fe9d6e7084a76b3313c1446740679be4676570c23b664fdc07e"),
                ModelFile::new("processor_config.json", 2_519, "ec47870f1091ea4f25539208387b45b902c92d0e3f997a30061ef88f73437ab0"),
                ModelFile::new("tokenizer.json", 752_051, "3f3d481deb073b64c2082e8c7860d487a3a62774bf4e9e4faac83007e181f246"),
                ModelFile::new("tokenizer_config.json", 881, "5c641c5b3f50702a60082690d27c1ce7fcb5a92c4a624793bcae0f21eda3d6e0"),
            ];
            model
        },
        {
            let mut model = ModelEntry::new(
                "asr-parakeet-redux",
                "Parakeet Redux 0.6B 1.58-bit",
                "Parakeet Redux",
            );
            model.role = Some("asr".to_string());
            model.component = true;
            model.backend = Some("transcribe.cpp".to_string());
            model.repo = Some("Nairod785/parakeet-redux-gguf".to_string());
            model.revision = Some("87cbc354ce32bc9fe144b5b7bcdd9c68538907a9".to_string());
            model.dir = Some("asr/asr-parakeet-redux".to_string());
            model.quantization = Some("TQ1_G128 + Q8_0".to_string());
            model.files = vec![ModelFile::new(
                "parakeet-redux-0.6b-TQ1_Q8_0.gguf",
                159_121_504,
                "74f43ba852479e86e29df92cdbc89aa8215c7e8070f711be424ff466415b6184",
            )];
            model.languages = languages(&["en", "de"]);
            model.pipelines = pipelines(&["cascade", "semi-full-duplex"]);
            model.vram_estimate_mb = Some(0);
            model.license = Some("CC-BY-4.0".to_string());
            model.capabilities = Some(json!({"asr": true, "streaming": false}));
            model.support = Some(Support::new(
                SupportStatus::Experimental,
                "Runs in Kiku via the separate transcribe.cpp Redux CPU worker. Fixed segments; not native streaming.",
            ));
            model
        },
        asr(
            "asr-parakeet-v3",
            "Parakeet TDT 0.6B v3",
            "parakeet-tdt-0.6b-v3:q8_0",
            "sakasegawa/parakeet-tdt-0.6b-v3-GGUF",
            "b7ed82dbfba6e63da0ef9cf5104f5fc67da44414",
            "parakeet-tdt-0.6B-v3-Q8_0.gguf",
            668_107_680,
            "7e61f3f5bb8db536ae649a541eb23349833d3d62565aff1da5bcd7c4f163639a",
        ),
        asr(
            "asr-nemotron35",
            "Nemotron 3.5 ASR Streaming 0.6B",
            "nemotron-3.5-asr-streaming-0.6b:q8_0",
            "sakasegawa/nemotron-3.5-asr-streaming-0.6b-GGUF",
            "5f72d56237241c7618d141509aafc0aa7f041c73",
            "nemotron-3.5-asr-streaming-0.6B-Q8_0.gguf",
            680_722_912,
            "31e92a211b3e7a2f13f050008472e756f15985fb2285adf6515b5d8b5c72a389",
        ),
        asr(
            "asr-qwen3-0.6b",
            "Qwen3-ASR 0.6B",
            "qwen3-asr-0.6b:q8_0",
            "sakasegawa/Qwen3-ASR-0.6B-GGUF",
            "e6744a19008a6296a361d58868077101e85d210b",
            "Qwen3-ASR-0.6B-Q8_0.gguf",
            841_502_336,
            "416e10c15b4a3d9002bd337d18fc450233fdf68502b6e10d1379d2789838afd0",
        ),
        asr(
            "asr-qwen3-1.7b",
            "Qwen3-ASR 1.7B",
            "qwen3-asr-1.7b:q8_0",
            "sakasegawa/Qwen3-ASR-1.7B-GGUF",
            "0403ffb5f8dd48f1e8b8dfc21544a9f4ae98dee5",
            "Qwen3-ASR-1.7B-Q8_0.gguf",
            2_176_109_216,
            "5f219b78a1d9c3b9e97da27708b36f8a0bc1bfc1650b541c0a6dbaf87c9a62d0",
        ),
    ]
});

/// All local ASR models.
pub fn asr_models() -> &'static [ModelEntry] {
    ASR_MODELS.as_slice()
}

/// Look a speech model up by ID.
pub fn model_by_id(id: &str) -> Option<&'static ModelEntry> {
    CATALOG.iter().find(|model| model.id == id)
}

/// Retired Haru choices migrate to the shipped Q6 file.
pub fn migrate_s2s_model_id(id: &str) -> String {
    if matches!(id, "haru-q4" | "haru-q5" | "haru-q8" | "haru-torch") {
        DEFAULT_S2S_MODEL_ID.to_string()
    } else {
        id.to_string()
    }
}

pub fn is_usable(model: Option<&ModelEntry>) -> bool {
    matches!(
        model.and_then(|model| model.support.as_ref()).map(|support| support.status),
        Some(SupportStatus::Supported | SupportStatus::Experimental)
    )
}

pub fn is_downloadable(model: Option<&ModelEntry>) -> bool {
    is_usable(model)
        || model
            .and_then(|model| model.support.as_ref())
            .is_some_and(|support| support.status == SupportStatus::DownloadOnly)
}

pub fn supports_pipeline(model: Option<&ModelEntry>, pipeline: &str) -> bool {
    model.is_some_and(|model| model.pipelines.iter().any(|value| value == pipeline))
}

pub fn pipeline_label(pipeline: &str) -> String {
    match pipeline {
        "cascade" => "the 3-layer cascade".to_string(),
        "semi-full-duplex" => "the semi-full-duplex pipeline".to_string(),
        other => other.to_string(),
    }
}

/// Why a pipeline cannot be selected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PipelineError {
    Unknown,
    Unsupported { label: String, pipeline: String },
}

impl fmt::Display for PipelineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown => f.write_str("Unknown pipeline. Use semi-full-duplex or cascade."),
            Self::Unsupported { label, pipeline } => {
                write!(f, "{label} does not support {}.", pipeline_label(pipeline))
            }
        }
    }
}

impl std::error::Error for PipelineError {}

/// Reject an unknown or unsupported pipeline with the same wording as JS.
pub fn ensure_pipeline<'a>(
    model: Option<&ModelEntry>,
    pipeline: &'a str,
) -> std::result::Result<&'a str, PipelineError> {
    if !PIPELINES.contains(&pipeline) {
        return Err(PipelineError::Unknown);
    }
    if !supports_pipeline(model, pipeline) {
        return Err(PipelineError::Unsupported {
            label: model.map(|model| model.label.clone()).unwrap_or_else(|| "This model".to_string()),
            pipeline: pipeline.to_string(),
        });
    }
    Ok(pipeline)
}

/// Speech provider whose voice list is public and keyed anonymously.
pub const SPEECH_ROUTER: &str = "api-openrouter";
/// Account stamp used instead of a user key for the public router list.
pub const SPEECH_PUBLIC_KEY: &str = "public-speech-catalog";
/// Providers with a private per-provider voice manifest.
pub const SPEECH_PROVIDERS: &[&str] = &["api-fish", "api-elevenlabs", SPEECH_ROUTER];

fn looks_like_secret(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 3
        && bytes[0].eq_ignore_ascii_case(&b's')
        && bytes[1].eq_ignore_ascii_case(&b'k')
        && (bytes[2] == b'-' || bytes[2] == b'_')
}

fn ascii_id(value: &str, max: usize, extra: &[u8]) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || extra.contains(&byte))
}

/// Provider voice ID: `^[a-zA-Z0-9_-]{1,40}$`, never a secret.
pub fn valid_speech_voice_id(value: &str) -> bool {
    ascii_id(value, 40, b"_-") && !looks_like_secret(value)
}

/// Provider model ID: `^[a-zA-Z0-9_.-]{1,64}$`, never a secret.
pub fn valid_speech_model_id(value: &str) -> bool {
    ascii_id(value, 64, b"_.-") && !looks_like_secret(value)
}

/// OpenRouter model ID: `owner/model` or `owner/model:tag`, one slash, the
/// model part at most 90 chars and an optional `:batch`/`:free` style tag.
pub fn router_model_id(value: &str) -> bool {
    let Some((owner, rest)) = value.split_once('/') else {
        return false;
    };
    if !ascii_id(owner, usize::MAX, b"._-") {
        return false;
    }
    let (model, tag) = match rest.split_once(':') {
        Some((model, tag)) => (model, Some(tag)),
        None => (rest, None),
    };
    if !ascii_id(model, 90, b"._-") {
        return false;
    }
    tag.is_none_or(|tag| ascii_id(tag, usize::MAX, b"_-"))
}

/// Speech model only usable for offline batch jobs, never a live call.
pub const BATCH_SPEECH_SUFFIX: &str = ":batch";

/// Whether a discovered OpenRouter model has no published voice and uses the
/// provider default instead. Mirrors the `defaults` rule in the JS catalog.
pub fn openrouter_default_voice_model(id: &str) -> bool {
    id.starts_with("fish-audio/")
        || matches!(
            id,
            "qwen/qwen-audio-3.1-tts-next" | "bytedance-seed/seed-audio-1-0"
        )
}

/// Fish Audio voice IDs are 32 hexadecimal characters. A blank voice field
/// selects the provider default; anything else must look like a Fish ID.
pub fn fish_default_voice(voice: &str) -> bool {
    voice.len() == 32 && voice.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Why a discovered OpenRouter model cannot be used for live speech today,
/// or `None` when it is selectable.
pub fn openrouter_unavailable_reason(id: &str, has_voice: bool) -> Option<&'static str> {
    if id.ends_with(BATCH_SPEECH_SUFFIX) {
        return Some("Batch only · unavailable in live calls");
    }
    if !has_voice && !openrouter_default_voice_model(id) {
        return Some("No compatible voice published");
    }
    None
}

/// Sample hosts that may play an existing provider preview.
const FISH_SAMPLE_HOSTS: &[&str] = &["platform.r2.fish.audio", "cdn.fish.audio", "assets.fish.audio"];
const ELEVEN_SAMPLE_HOSTS: &[&str] = &["cdn.elevenlabs.io", "eleven-public-prod.storage.googleapis.com"];
const ELEVEN_API_HOSTS: &[&str] = &["api.us.elevenlabs.io", "api.eu.elevenlabs.io", "api.elevenlabs.io"];

/// First trusted sample URL on a provider voice item.
///
/// Ported from `sampleUrl` in `voice-preview.js`: only an existing provider
/// sample is playable, never caller text or a caller-supplied URL. HTTPS,
/// no credentials, no explicit port and a reviewed host are required.
pub fn sample_url(provider_id: &str, item: &Value) -> Option<String> {
    let fish = provider_id == "api-fish";
    if !fish && provider_id != "api-elevenlabs" {
        return None;
    }
    if fish {
        let taken_down = item.get("dmca_taken_down").and_then(Value::as_bool) == Some(true);
        let state = item.get("state").and_then(Value::as_str);
        if taken_down
            || state.is_some_and(|state| !state.is_empty() && !matches!(state, "trained" | "ready"))
        {
            return None;
        }
    }
    let candidates: Vec<&str> = if fish {
        item.get("samples")
            .and_then(Value::as_array)
            .map(|samples| {
                samples
                    .iter()
                    .filter_map(|sample| sample.get("audio").and_then(Value::as_str))
                    .collect()
            })
            .unwrap_or_default()
    } else {
        item.get("preview_url")
            .and_then(Value::as_str)
            .into_iter()
            .collect()
    };
    let voice_id = item.get("voice_id").and_then(Value::as_str).unwrap_or_default();
    candidates
        .into_iter()
        .find_map(|raw| trusted_sample_url(provider_id, raw, voice_id))
}

fn trusted_sample_url(provider_id: &str, raw: &str, voice_id: &str) -> Option<String> {
    if raw.chars().count() > 4096 {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return None;
    }
    let host = url.host_str().unwrap_or_default();
    let path = url.path();
    let fish = provider_id == "api-fish";
    let trusted = if fish {
        FISH_SAMPLE_HOSTS.contains(&host)
    } else {
        (host == "storage.googleapis.com" && path.starts_with("/eleven-public-prod/"))
            || (ELEVEN_API_HOSTS.contains(&host)
                && path == format!("/v1/voices/{voice_id}/previews/audio").as_str())
            || ELEVEN_SAMPLE_HOSTS.contains(&host)
    };
    trusted.then(|| url.to_string())
}

/// OpenRouter voice ID: `^[a-z0-9._:-]{1,128}$`, never a secret.
pub fn router_voice_id(value: &str) -> bool {
    ascii_id(value, 128, b"._:-") && !looks_like_secret(value)
}

/// User-facing explanation for a provider HTTP status.
pub fn speech_failure(status: u16) -> &'static str {
    match status {
        401 | 403 => "Check the API key and voice read permissions.",
        429 | 402 => "Check your quota and retry later.",
        _ => "The voice catalog is unavailable. Try Fetch again.",
    }
}

/// Account fingerprint stored in a private voice manifest.
pub fn speech_account_stamp(key: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"kiku-voice-list\0");
    hasher.update(key.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

const CHARACTER_MODELS: &[&str] = &[
    "assemblyai/assemblyai-tts-1",
    "assemblyai/assemblyai-tts-1-1",
    "bytedance-seed/seed-tts-3-0",
    "canopylabs/orpheus-3b-0.1-ft",
    "deepgram/aura-2",
    "deepgram/flux-tts",
    "elevenlabs/eleven-flash-v2",
    "elevenlabs/eleven-flash-v2.5",
    "elevenlabs/eleven-multilingual-v2",
    "elevenlabs/eleven-turbo-v2",
    "elevenlabs/eleven-turbo-v2.5",
    "elevenlabs/eleven-v3",
    "elevenlabs/eleven-v3-conversational",
    "elevenlabs/eleven-v4",
    "elevenlabs/eleven-v4-turbo",
    "hexgrad/kokoro-82m",
    "heygen/heygen-voice-1",
    "heygen/heygen-voice-1-turbo",
    "microsoft/mai-voice-2",
    "microsoft/mai-voice-2-flash",
    "microsoft/mai-voice-2.1",
    "microsoft/mai-voice-2.1-flash",
    "minimax/speech-2.8-hd",
    "minimax/speech-2.8-turbo",
    "mistralai/voxtral-mini-tts-2603",
    "mistralai/voxtral-mini-tts-3-0",
    "qwen/qwen-audio-3.0-tts-flash",
    "qwen/qwen-audio-3.0-tts-plus",
    "qwen/qwen-audio-3.1-tts-plus",
    "qwen/qwen3-tts-1.7b",
    "sesame/csm-1b",
    "speechify/simba-3.5",
    "x-ai/grok-voice-tts-1.0",
];

const TOKEN_MODELS: &[&str] = &[
    "google/gemini-2.5-pro-tts",
    "google/gemini-2.5-flash-tts",
    "google/gemini-3.1-flash-tts-preview",
    "google/gemini-3.8-flash-lite-tts",
    "google/gemini-3.8-flash-tts",
    "qwen/qwen-audio-3.1-tts-flash",
    "qwen/qwen-audio-3.1-tts-next",
];

fn valid_rate_string(value: &str) -> bool {
    let bytes = value.as_bytes();
    let mut index = 0;
    let start = index;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
    }
    if index == start {
        return false;
    }
    if index < bytes.len() && bytes[index] == b'.' {
        index += 1;
        let digits = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index == digits {
            return false;
        }
    }
    if index < bytes.len() && (bytes[index] == b'e' || bytes[index] == b'E') {
        index += 1;
        if index < bytes.len() && bytes[index] == b'-' {
            index += 1;
        }
        let digits = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index == digits {
            return false;
        }
    }
    index == bytes.len()
}

fn rate_value(value: &Value) -> Option<f64> {
    let raw = match value {
        Value::Number(number) => number.as_f64()?,
        Value::String(text) => {
            if !valid_rate_string(text) {
                return None;
            }
            text.parse::<f64>().ok()?
        }
        _ => return None,
    };
    if !raw.is_finite() || raw < 0.0 || !(raw * 1e6).is_finite() {
        return None;
    }
    Some(raw)
}

fn is_zero(value: &Value) -> bool {
    match value {
        Value::Number(number) => number.as_f64() == Some(0.0),
        Value::String(text) => text == "0",
        _ => false,
    }
}

/// Map a reviewed model and its public rates to a catalogue price estimate.
pub fn speech_price(id: &str, pricing: &Value) -> Option<Value> {
    let pricing = pricing.as_object()?;
    let input = rate_value(pricing.get("prompt")?)?;
    let output = rate_value(pricing.get("completion")?)?;
    for (key, value) in pricing {
        if key != "prompt" && key != "completion" && !is_zero(value) {
            return None;
        }
    }
    if input == 0.0 && output == 0.0 {
        return Some(json!({"unit": "free", "minute": 0}));
    }
    if id.starts_with("fish-audio/") && output == 0.0 {
        return Some(json!({
            "unit": "bytes",
            "input": input,
            "minute": input * 900.0,
        }));
    }
    if CHARACTER_MODELS.contains(&id) && output == 0.0 {
        return Some(json!({
            "unit": "characters",
            "input": input,
            "minute": input * 900.0,
        }));
    }
    if TOKEN_MODELS.contains(&id) && output != 0.0 {
        return Some(json!({
            "unit": "tokens",
            "input": input,
            "output": output,
            "minute": input * 225.0 + output * 1500.0,
        }));
    }
    if id == "bytedance-seed/seed-audio-1-5" && input == 0.0 {
        return Some(json!({
            "unit": "seconds",
            "output": output,
            "minute": output * 60.0,
        }));
    }
    None
}

fn valid_saved_voice(value: &Value, router: bool) -> bool {
    let Some(voice) = value.as_object() else {
        return false;
    };
    let name = voice.get("name").and_then(Value::as_str);
    let id = voice.get("id").and_then(Value::as_str);
    if name.is_none() {
        return false;
    }
    if router {
        id.is_some_and(router_voice_id)
            && voice.get("model").and_then(Value::as_str).is_some_and(router_model_id)
    } else {
        id.is_some_and(valid_speech_voice_id)
    }
}

/// Whether a fetched catalog flags this voice as playable from an existing
/// provider sample. Only the availability flag is saved, never the URL.
pub fn voice_preview_allowed(catalog: &Value, voice: &str) -> bool {
    catalog
        .get("voices")
        .and_then(Value::as_array)
        .is_some_and(|voices| {
            voices.iter().any(|candidate| {
                candidate.get("id").and_then(Value::as_str) == Some(voice)
                    && candidate.get("preview").and_then(Value::as_bool) == Some(true)
            })
        })
}

/// Private per-provider voice manifest cache.
///
/// Mirrors the synchronous part of `SpeechCatalog`: it validates a saved
/// manifest against the current account fingerprint and keeps the parsed data
/// in memory. Provider fetches stay with the TTS transport port.
#[derive(Debug)]
pub struct SpeechCatalog {
    dir: Option<PathBuf>,
    cache: Mutex<HashMap<String, Option<Value>>>,
}

impl SpeechCatalog {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: Some(dir.into()),
            cache: Mutex::new(HashMap::new()),
        }
    }

    pub fn in_memory() -> Self {
        Self {
            dir: None,
            cache: Mutex::new(HashMap::new()),
        }
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// Manifest path for one provider.
    pub fn file(&self, id: &str) -> Result<PathBuf> {
        if !SPEECH_PROVIDERS.contains(&id) {
            return Err(ConfigError::new("Unknown speech provider."));
        }
        let dir = self
            .dir
            .as_deref()
            .ok_or_else(|| ConfigError::new("No speech catalog directory."))?;
        Ok(dir.join(format!("voices-{id}.json")))
    }

    /// Drop the cached list and the private manifest for a provider.
    pub fn forget(&self, id: &str) {
        self.lock().remove(id);
        if self.dir.is_some()
            && let Ok(path) = self.file(id)
        {
            let _ = fs::remove_file(path);
        }
    }

    /// Return a validated manifest, if the account matches and its shape is safe.
    pub fn get(&self, id: &str, key: &str) -> Option<Value> {
        let key = if id == SPEECH_ROUTER { SPEECH_PUBLIC_KEY } else { key };
        if key.is_empty() {
            return None;
        }
        let mut cache = self.lock();
        if !cache.contains_key(id) {
            let value = self.load(id, key);
            cache.insert(id.to_string(), value);
        }
        cache.get(id).cloned().flatten()
    }

    /// Whether a saved catalog may play an existing provider sample.
    ///
    /// Mirrors the guard in `SpeechCatalog.preview`: only Fish Audio and
    /// ElevenLabs, a configured key, a safe voice id and a saved voice that
    /// was fetched with `preview: true` qualify.
    pub fn preview_ready(&self, id: &str, key: &str, voice: &str) -> bool {
        if !matches!(id, "api-fish" | "api-elevenlabs")
            || key.is_empty()
            || !valid_speech_voice_id(voice)
        {
            return false;
        }
        self.get(id, key)
            .as_ref()
            .is_some_and(|catalog| voice_preview_allowed(catalog, voice))
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Option<Value>>> {
        self.cache.lock().unwrap_or_else(|poison| poison.into_inner())
    }

    fn load(&self, id: &str, key: &str) -> Option<Value> {
        let path = self.file(id).ok()?;
        let raw = fs::read_to_string(path).ok()?;
        let saved: Value = serde_json::from_str(&raw).ok()?;
        let object = saved.as_object()?;
        if object.get("version").and_then(Value::as_f64) != Some(1.0) {
            return None;
        }
        if object.get("account").and_then(Value::as_str) != Some(speech_account_stamp(key).as_str()) {
            return None;
        }
        let voices = object.get("voices")?.as_array()?;
        let router = id == SPEECH_ROUTER;
        if !voices.iter().all(|voice| valid_saved_voice(voice, router)) {
            return None;
        }
        let models = object.get("models")?.as_array()?;
        let models_valid = models.iter().all(|model| {
            model.as_str().is_some_and(|value| {
                if router { router_model_id(value) } else { valid_speech_model_id(value) }
            })
        });
        if !models_valid {
            return None;
        }
        let mut data = object.clone();
        data.remove("account");
        data.remove("version");
        Some(Value::Object(data))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex64(value: &str) -> bool {
        value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
    }

    fn temp_catalog() -> (tempfile::TempDir, SpeechCatalog) {
        let dir = tempfile::tempdir().unwrap();
        let catalog = SpeechCatalog::new(dir.path());
        (dir, catalog)
    }

    fn manifest(key: &str, voices: Value, models: Value) -> Value {
        json!({
            "version": 1,
            "account": speech_account_stamp(key),
            "voices": voices,
            "models": models,
            "limited": false,
            "updated": 1,
        })
    }

    fn write_manifest(catalog: &SpeechCatalog, id: &str, value: &Value) {
        fs::write(catalog.file(id).unwrap(), serde_json::to_vec(value).unwrap()).unwrap();
    }

    #[test]
    fn catalog_matches_js_ids_and_haru_pin() {
        assert_eq!(
            CATALOG.iter().map(|model| model.id.as_str()).collect::<Vec<_>>(),
            ["haru-q6", "saturn", "personaplex", "moshika", "moshiko", "minicpm-o", "sov-omni-1-mini"]
        );
        let haru = model_by_id("haru-q6").unwrap();
        assert_eq!(haru.label, "Haru-4B Q6_K");
        assert_eq!(haru.short, "Haru Q6_K");
        assert_eq!(haru.family.as_deref(), Some("Haru-4B"));
        assert_eq!(haru.dir.as_deref(), Some("Haru-4B-Q6_K"));
        assert_eq!(haru.size, Some(5_605_707_520));
        assert_eq!(haru.files.len(), 1);
        assert_eq!(haru.files[0].size, 5_605_707_520);
        assert_eq!(
            haru.files[0].sha256,
            "8db05e86acca046bc183d4e30fbda22ac775ba4767ae5a10bcd0d48f8d7db793"
        );
        assert_eq!(haru.vram_estimate_mb, Some(8_200));
        assert_eq!(haru.pipelines, ["semi-full-duplex"]);
        assert!(is_usable(Some(haru)));
        assert!(is_downloadable(Some(haru)));
        assert_eq!(
            CATALOG.iter().filter(|model| model.family.as_deref() == Some("Haru-4B")).count(),
            1
        );
        assert!(model_by_id("haru-q4").is_none());
    }

    #[test]
    fn retired_haru_choices_migrate_to_q6() {
        for id in ["haru-q4", "haru-q5", "haru-q8", "haru-torch"] {
            assert_eq!(migrate_s2s_model_id(id), "haru-q6");
            assert!(model_by_id(id).is_none());
        }
        assert_eq!(migrate_s2s_model_id("personaplex"), "personaplex");
        assert_eq!(migrate_s2s_model_id("moshika"), "moshika");
    }

    #[test]
    fn blocked_and_download_only_entries_stay_unusable() {
        let blocked = [("saturn", SupportStatus::Blocked), ("minicpm-o", SupportStatus::Blocked)];
        for (id, status) in blocked {
            let model = model_by_id(id).unwrap();
            assert_eq!(model.support.as_ref().unwrap().status, status);
            assert!(!is_usable(Some(model)));
            assert!(!is_downloadable(Some(model)));
            assert!(model.support.as_ref().unwrap().reason.len() > 40);
        }
        let external = model_by_id("sov-omni-1-mini").unwrap();
        assert_eq!(external.support.as_ref().unwrap().status, SupportStatus::DownloadOnly);
        assert!(!is_usable(Some(external)));
        assert!(is_downloadable(Some(external)));
        assert!(!supports_pipeline(Some(external), "semi-full-duplex"));
        assert!(!supports_pipeline(Some(external), "cascade"));
    }

    #[test]
    fn moshi_models_pin_every_file() {
        for id in ["personaplex", "moshika", "moshiko"] {
            let model = model_by_id(id).unwrap();
            assert_eq!(model.backend.as_deref(), Some("moshi"));
            assert_eq!(model.pipelines, ["semi-full-duplex"]);
            assert!(model.files.len() >= if id == "moshiko" { 3 } else { 4 });
            for file in &model.files {
                assert!(file.size > 0, "{id}/{}", file.name);
                assert!(hex64(&file.sha256), "{id}/{}", file.name);
            }
            assert_eq!(model.capabilities.as_ref().unwrap()["fullDuplex"], true);
        }
        let personaplex = model_by_id("personaplex").unwrap();
        assert_eq!(personaplex.capability_bool("voiceCloning"), Some(true));
        assert!(personaplex.support.as_ref().unwrap().reason.contains("frames/s"));
        assert_eq!(personaplex.tool.as_deref(), Some("personaplex"));
        assert_eq!(model_by_id("moshika").unwrap().tool.as_deref(), Some("moshi-sts"));
        assert_eq!(
            model_by_id("moshika").unwrap().support.as_ref().unwrap().status,
            SupportStatus::Experimental
        );
        assert!(model_by_id("moshiko").unwrap().manual_download);
        assert_eq!(model_by_id("moshiko").unwrap().moshi_quantize.as_deref(), Some("q4_k"));
    }

    #[test]
    fn sov_omni_manifest_is_complete() {
        let model = model_by_id("sov-omni-1-mini").unwrap();
        let shards = model
            .files
            .iter()
            .filter(|file| file.name.starts_with("model-") && file.name.ends_with(".safetensors"))
            .count();
        assert_eq!(shards, 14);
        assert_eq!(model.files.len(), 29);
        assert!(model.files.iter().all(|file| file.size > 0 && hex64(&file.sha256)));
        assert_eq!(model.revision.as_deref(), Some("7afe5258479f60e3a1f00d44070fd8ced82f3bb4"));
        assert_eq!(model.backend.as_deref(), Some("vLLM (external)"));
        assert_eq!(model.capability_bool("fullDuplex"), Some(false));
        assert_eq!(model.capability_bool("audioInput"), Some(true));
    }

    #[test]
    fn every_catalog_model_declares_its_pipelines() {
        for model in CATALOG.iter() {
            assert!(
                model.pipelines.is_empty() == (model.support.as_ref().unwrap().status == SupportStatus::DownloadOnly),
                "{}",
                model.id
            );
            for pipeline in &model.pipelines {
                assert!(PIPELINES.contains(&pipeline.as_str()), "{}", model.id);
            }
            if model.capability_bool("fullDuplex") == Some(true) {
                assert!(supports_pipeline(Some(model), "semi-full-duplex"), "{}", model.id);
                assert!(!supports_pipeline(Some(model), "cascade"), "{}", model.id);
            }
        }
        assert_eq!(PIPELINES, ["semi-full-duplex", "cascade"]);
    }

    #[test]
    fn pipeline_helpers_keep_the_js_wording() {
        let haru = model_by_id("haru-q6");
        assert_eq!(ensure_pipeline(haru, "semi-full-duplex").unwrap(), "semi-full-duplex");
        assert_eq!(pipeline_label("cascade"), "the 3-layer cascade");
        assert_eq!(pipeline_label("semi-full-duplex"), "the semi-full-duplex pipeline");
        assert_eq!(pipeline_label("turbo"), "turbo");
        let error = ensure_pipeline(haru, "cascade").unwrap_err();
        assert_eq!(
            error.to_string(),
            "Haru-4B Q6_K does not support the 3-layer cascade."
        );
        assert_eq!(
            ensure_pipeline(haru, "turbo").unwrap_err(),
            PipelineError::Unknown
        );
        assert_eq!(
            ensure_pipeline(None, "cascade").unwrap_err().to_string(),
            "This model does not support the 3-layer cascade."
        );
        assert!(supports_pipeline(None, "cascade") == false);
    }

    #[test]
    fn catalog_serializes_camel_case_fields() {
        let model = serde_json::to_value(model_by_id("moshiko").unwrap()).unwrap();
        assert_eq!(model["moshiQuantize"], "q4_k");
        assert_eq!(model["manualDownload"], true);
        assert_eq!(model["vramEstimateMb"], 8_192);
        assert_eq!(model["support"]["status"], "experimental");
        assert_eq!(model["pipelines"][0], "semi-full-duplex");
        let haru = serde_json::to_value(model_by_id("haru-q6").unwrap()).unwrap();
        assert_eq!(haru["files"][0]["sha256"], "8db05e86acca046bc183d4e30fbda22ac775ba4767ae5a10bcd0d48f8d7db793");
        assert!(haru.get("manualDownload").is_none());
        let edition = serde_json::to_value(
            TEXT_MODELS.iter().find(|model| model.id == "dialog-moe-granite-tiny-original").unwrap(),
        )
        .unwrap();
        assert_eq!(edition["resources"]["fullGpuMiB"].as_u64(), Some(6_144));
        assert_eq!(edition["resources"]["downloadBytes"].as_u64(), Some(4_230_976_352));
    }

    #[test]
    fn text_catalog_transcribes_every_bundle() {
        assert_eq!(TEXT_MODELS.len(), 48);
        assert_eq!(TEXT_MODELS[0].id, DEFAULT_DIALOG_ID);
        assert_eq!(TEXT_MODELS[0].quantization.as_deref(), Some("FP32"));
        assert_eq!(TEXT_MODELS[0].preferred_backend.as_deref(), Some("cpu"));
        assert!(TEXT_MODELS.iter().all(|model| model.pipelines == ["cascade"]));
        assert!(TEXT_MODELS.iter().all(|model| model.component && model.files.len() == 1));
        assert!(TEXT_MODELS.iter().all(|model| hex64(&model.files[0].sha256)));
        assert_eq!(TEXT_MODELS.iter().filter(|model| model.role.as_deref() == Some("dialog")).count(), 40);
        assert_eq!(TEXT_MODELS.iter().filter(|model| model.role.as_deref() == Some("brain")).count(), 8);

        let moe: Vec<_> = TEXT_MODELS
            .iter()
            .filter(|model| model.id.starts_with("dialog-moe-"))
            .collect();
        assert_eq!(moe.len(), 15);
        assert_eq!(moe.iter().map(|model| model.dir.as_ref().unwrap()).collect::<std::collections::HashSet<_>>().len(), 15);
        assert_eq!(moe.iter().map(|model| &model.files[0].sha256).collect::<std::collections::HashSet<_>>().len(), 15);
        for family in [
            "dialog-moe-granite-tiny",
            "dialog-moe-lfm-8b",
            "dialog-moe-lfm-24b",
            "dialog-moe-gemma-26b",
            "dialog-moe-qwen-30b",
        ] {
            let entries: Vec<_> = moe
                .iter()
                .filter(|model| model.resources.as_ref().unwrap().family.as_deref() == Some(family))
                .collect();
            assert_eq!(entries.len(), 3, "{family}");
            assert_eq!(
                entries.iter().map(|model| model.resources.as_ref().unwrap().edition.as_deref().unwrap()).collect::<Vec<_>>(),
                ["Original", "Unsloth", "Abliterated"]
            );
            for entry in entries {
                assert_eq!(entry.manual_selection, true);
                assert_eq!(entry.role.as_deref(), Some("dialog"));
                assert_eq!(entry.support.as_ref().unwrap().status, SupportStatus::Experimental);
                assert_eq!(entry.label.contains(entry.quantization.as_deref().unwrap()), true);
                let resources = entry.resources.as_ref().unwrap();
                assert_eq!(resources.download_bytes, Some(entry.files[0].size));
                assert!(resources.full_gpu_mib.unwrap() * 1024 * 1024 > entry.files[0].size);
                assert_eq!(resources.experts.is_some(), true);
            }
        }
        assert_eq!(moe.iter().filter(|model| model.resources.as_ref().unwrap().auto_cpu == Some(true)).count(), 9);
        let granite = moe
            .iter()
            .find(|model| model.id == "dialog-moe-granite-tiny-original")
            .unwrap();
        assert_eq!(granite.resources.as_ref().unwrap().full_gpu_mib, Some(6_144));
        assert_eq!(granite.resources.as_ref().unwrap().source.as_deref(), Some("ibm-granite"));
        assert_eq!(granite.resources.as_ref().unwrap().experts.as_deref(), Some("6 of 64"));
    }

    #[test]
    fn lfm3_editions_stay_outside_the_moe_group() {
        let lfm3: Vec<_> = TEXT_MODELS
            .iter()
            .filter(|model| model.id.starts_with("dialog-lfm3-"))
            .collect();
        assert_eq!(
            lfm3.iter().map(|model| model.resources.as_ref().unwrap().edition.as_deref().unwrap()).collect::<Vec<_>>(),
            ["Original", "Abliterated", "Uncensored"]
        );
        assert_eq!(
            lfm3.iter().map(|model| model.quantization.as_deref().unwrap()).collect::<Vec<_>>(),
            ["Q6_K", "Q6_K", "AD-Q6_K"]
        );
        assert_eq!(
            lfm3.iter().map(|model| model.resources.as_ref().unwrap().source.as_deref().unwrap()).collect::<Vec<_>>(),
            ["LiquidAI", "Vortecks", "AtomicChat"]
        );
        for model in lfm3 {
            let resources = model.resources.as_ref().unwrap();
            assert_eq!(resources.experts, None);
            assert_eq!(model.dir, Some(format!("text/{}", model.id)));
            assert_eq!(model.license.as_deref(), Some("LFM-1.0"));
            assert_eq!(resources.auto_cpu, Some(false));
        }
    }

    #[test]
    fn compact_editions_keep_distinct_sources_digests_and_paths() {
        let compact: Vec<_> = TEXT_MODELS
            .iter()
            .filter(|model| {
                ["dialog-minicpm5-2b", "dialog-ministral3-3b", "dialog-granite42-3b"]
                    .iter()
                    .any(|family| {
                        model.id == *family || model.id.starts_with(&format!("{family}-"))
                    })
            })
            .collect();
        assert_eq!(compact.len(), 9);
        assert_eq!(
            compact.iter().map(|model| model.dir.as_ref().unwrap()).collect::<std::collections::HashSet<_>>().len(),
            9
        );
        assert_eq!(
            compact.iter().map(|model| &model.files[0].sha256).collect::<std::collections::HashSet<_>>().len(),
            9
        );
        let expected: &[(&str, &[(&str, &str)])] = &[
            ("dialog-minicpm5-2b", &[("Original", "openbmb"), ("Abliterated", "Abiray"), ("Heretic", "saidutta69")]),
            (
                "dialog-ministral3-3b",
                &[
                    ("Original", "mistralai"),
                    ("Unsloth", "unsloth"),
                    ("Abliterated", "mradermacher"),
                    ("Original Q8", "mistralai"),
                ],
            ),
            ("dialog-granite42-3b", &[("Original", "ibm-granite"), ("Abliterated", "mradermacher")]),
        ];
        for (family, editions) in expected {
            let rows: Vec<_> = compact
                .iter()
                .filter(|model| model.resources.as_ref().unwrap().family.as_deref() == Some(*family))
                .collect();
            assert_eq!(rows.len(), editions.len(), "{family}");
            for ((edition, source), model) in editions.iter().zip(rows) {
                let resources = model.resources.as_ref().unwrap();
                assert_eq!(resources.edition.as_deref(), Some(*edition), "{}", model.id);
                assert_eq!(resources.source.as_deref(), Some(*source), "{}", model.id);
                assert_eq!(model.dir, Some(format!("text/{}", model.id)));
                assert_eq!(model.role.as_deref(), Some("dialog"));
                assert_eq!(model.backend.as_deref(), Some("llama.cpp"));
                assert_eq!(resources.experts, None);
                assert_eq!(model.pipelines, ["cascade"]);
                assert_eq!(model.files.len(), 1);
                assert!(hex64(&model.files[0].sha256));
                assert_eq!(resources.download_bytes, Some(model.files[0].size));
                assert!(resources.conversation_review.is_some(), "{}", model.id);
                if model.id != "dialog-ministral3-3b" {
                    assert!(model.manual_selection);
                    assert!(model.files[0].name.ends_with("-Q4_K_M.gguf"));
                }
            }
        }
    }

    #[test]
    fn existing_ministral_q8_selection_and_weights_stay_valid() {
        let model = TEXT_MODELS
            .iter()
            .find(|model| model.id == "dialog-ministral3-3b")
            .unwrap();
        assert_eq!(model.files[0].name, "Ministral-3-3B-Instruct-2512-Q8_0.gguf");
        assert_eq!(
            model.files[0].sha256,
            "8c2b72eb5861304fcfd5e82f1eddd6efa4115737f4239fd216a028a8852413ef"
        );
        assert!(!model.manual_selection);
        assert_eq!(model.vram_estimate_mb, Some(5_120));
        assert_eq!(model.quantization.as_deref(), Some("Q8_0"));
        assert_eq!(model.label, "Ministral 3 3B Instruct · Original Q8 · Q8_0");
        let resources = model.resources.as_ref().unwrap();
        assert_eq!(resources.edition.as_deref(), Some("Original Q8"));
        assert_eq!(resources.full_gpu_mib, Some(5_120));
        assert_eq!(resources.download_bytes, Some(3_652_204_704));
        assert!(TEXT_MODELS
            .iter()
            .filter(|candidate| candidate.id == "dialog-ministral3-3b")
            .count()
            == 1);
    }

    #[test]
    fn qwen35_abliterated_q6_is_a_separate_opt_in_file() {
        let model = TEXT_MODELS
            .iter()
            .find(|model| model.id == "dialog-qwen35-4b-abliterated-q6")
            .unwrap();
        assert_eq!(model.repo.as_deref(), Some("mradermacher/Huihui-Qwen3.5-4B-abliterated-GGUF"));
        assert_eq!(model.revision.as_deref(), Some("9d3aebb998fcf084086a3d1c60c31035fcfbf8e1"));
        assert_eq!(
            model.files,
            [ModelFile::new(
                "Huihui-Qwen3.5-4B-abliterated.Q6_K.gguf",
                3_464_056_128,
                "8deb9dcea61455b5c2ca5523e08c41c5c5d884c6180e4536dd85f6b51c37c7c6",
            )]
        );
        assert_eq!(model.quantization.as_deref(), Some("Q6_K"));
        assert_eq!(model.role.as_deref(), Some("dialog"));
        assert!(model.manual_selection);
        for id in ["dialog-qwen35-4b-q6", "dialog-qwen35-heretic"] {
            let other = TEXT_MODELS.iter().find(|m| m.id == id).unwrap();
            assert_ne!(model.dir, other.dir);
            assert_ne!(model.files[0].sha256, other.files[0].sha256);
        }
        let resources = model.resources.as_ref().unwrap();
        assert_eq!(resources.download_bytes, Some(3_464_056_128));
        assert_eq!(resources.source.as_deref(), Some("mradermacher"));
        assert_eq!(resources.full_gpu_mib, Some(4_608));
        assert_eq!(resources.family, None);
    }

    #[test]
    fn conversation_reviews_stay_with_their_exact_file() {
        let rated: Vec<_> = TEXT_MODELS
            .iter()
            .filter_map(|model| {
                model
                    .resources
                    .as_ref()
                    .and_then(|resources| resources.conversation_review.as_ref())
                    .map(|review| (model, review))
            })
            .collect();
        assert_eq!(rated.len(), CONVERSATION_RATINGS.len());
        for (id, sha256, scores, note) in CONVERSATION_RATINGS.iter().map(|rating| {
            (rating.id, rating.sha256, rating.scores, rating.note)
        }) {
            let model = TEXT_MODELS.iter().find(|model| model.id == id).unwrap();
            assert_eq!(model.role.as_deref(), Some("dialog"), "{id}");
            assert_eq!(model.files[0].sha256, sha256, "{id}");
            let review = model
                .resources
                .as_ref()
                .and_then(|resources| resources.conversation_review.as_ref())
                .unwrap_or_else(|| panic!("missing review for {id}"));
            assert_eq!(review.scores, scores.to_vec(), "{id}");
            assert_eq!(review.note, note, "{id}");
            assert_eq!(review.scores.len(), 12, "{id}");
            assert!(review.scores.iter().all(|score| *score <= 3), "{id}");
        }
        for model in TEXT_MODELS.iter() {
            let reviewed = CONVERSATION_RATINGS.iter().any(|rating| rating.id == model.id);
            assert_eq!(
                model.resources.as_ref().and_then(|resources| resources.conversation_review.as_ref()).is_some(),
                reviewed,
                "{}",
                model.id
            );
        }
        // A review-only entry serializes only the review.
        let inline = serde_json::to_value(
            TEXT_MODELS.iter().find(|model| model.id == "dialog-qwen35-4b-q6").unwrap(),
        )
        .unwrap();
        assert_eq!(inline["resources"]["conversationReview"]["scores"].as_array().unwrap().len(), 12);
        assert!(inline["resources"].get("family").is_none());
        assert!(inline["resources"].get("downloadBytes").is_none());
    }

    #[test]
    fn asr_catalog_is_complete() {
        assert_eq!(ASR_MODELS.len(), 6);
        assert!(ASR_MODELS.iter().all(|model| model.role.as_deref() == Some("asr")));
        assert!(ASR_MODELS.iter().all(|model| model.component));
        assert!(ASR_MODELS.iter().all(|model| {
            model.pipelines == ["cascade", "semi-full-duplex"]
                && model.languages == ["en", "de"]
                && model.capability_bool("asr") == Some(true)
        }));
        let native = ASR_MODELS.iter().find(|model| model.id == "asr-nemotron35-stream").unwrap();
        assert_eq!(native.files.len(), 6);
        assert_eq!(native.backend.as_deref(), Some("nemotron-stream"));
        assert_eq!(native.license.as_deref(), Some("OpenMDW-1.1"));
        assert_eq!(native.capability_bool("streaming"), Some(true));
        assert_eq!(
            ASR_MODELS.iter().find(|model| model.id == "asr-parakeet-v3").unwrap().speech_name.as_deref(),
            Some("parakeet-tdt-0.6b-v3:q8_0")
        );
    }

    #[test]
    fn speech_ids_and_account_stamps_are_strict() {
        assert!(valid_speech_voice_id("voice_1"));
        assert!(valid_speech_voice_id("en-US_1"));
        assert!(!valid_speech_voice_id("sk-secret"));
        assert!(!valid_speech_voice_id("bad id"));
        assert!(!valid_speech_voice_id(""));
        assert!(!valid_speech_voice_id(&"a".repeat(41)));
        assert!(valid_speech_model_id("eleven_flash_v2_5"));
        assert!(valid_speech_model_id("model.1"));
        assert!(!valid_speech_model_id("sk_secret"));
        assert!(!valid_speech_model_id(&"a".repeat(65)));
        assert!(router_model_id("demo/a"));
        assert!(router_model_id("owner.with-dots/model_1"));
        assert!(router_model_id("fish-audio/s3-pro:free"));
        assert!(router_model_id("google/gemini-3.8-flash-tts:batch"));
        assert!(router_model_id("demo/a:FREE_1"));
        assert!(!router_model_id("demo/a:"));
        assert!(!router_model_id("demo/a:b/c"));
        assert!(!router_model_id("demo/a:b c"));
        assert!(!router_model_id("demo/a::b"));
        assert!(!router_model_id("demo"));
        assert!(!router_model_id("demo/a/b"));
        assert!(!router_model_id("/model"));
        assert!(!router_model_id(&format!("owner/{}", "a".repeat(91))));
        assert!(router_model_id(&format!("owner/{}:free", "a".repeat(90))));
        assert!(!router_model_id(&format!("owner/{}:free", "a".repeat(91))));
        assert!(fish_default_voice(&"a1B2c3D4e5F6a7B8c9D0e1F2a3B4c5D6"));
        assert!(!fish_default_voice(&"a".repeat(31)));
        assert!(!fish_default_voice(&"a".repeat(33)));
        assert!(!fish_default_voice(&"g".repeat(32)));
        assert!(router_voice_id("en-US:Demo.1"));
        assert!(!router_voice_id("sk-secret"));
        assert!(!router_voice_id("with space"));
        assert_eq!(speech_failure(401), "Check the API key and voice read permissions.");
        assert_eq!(speech_failure(403), "Check the API key and voice read permissions.");
        assert_eq!(speech_failure(429), "Check your quota and retry later.");
        assert_eq!(speech_failure(402), "Check your quota and retry later.");
        assert_eq!(speech_failure(500), "The voice catalog is unavailable. Try Fetch again.");

        let stamp = speech_account_stamp("secret");
        assert!(hex64(&stamp));
        assert_eq!(stamp, "41ac0aae463b40061b3db49b0858ddc7ef7ea3a64d4836e0c53d2af69c331653");
        assert_eq!(stamp, speech_account_stamp("secret"));
        assert_ne!(stamp, speech_account_stamp("other"));
    }

    #[test]
    fn speech_price_maps_reviewed_units() {
        let free = speech_price("demo/free", &json!({"prompt": 0, "completion": 0})).unwrap();
        assert_eq!(free["unit"], "free");
        assert_eq!(free["minute"], 0);
        let characters =
            speech_price("hexgrad/kokoro-82m", &json!({"prompt": "0.00000099", "completion": "0"}))
                .unwrap();
        assert_eq!(characters["unit"], "characters");
        assert!((characters["minute"].as_f64().unwrap() - 0.000891).abs() < 1e-12);
        let tokens = speech_price(
            "google/gemini-2.5-flash-tts",
            &json!({"prompt": 0.0000005, "completion": 0.00001}),
        )
        .unwrap();
        assert_eq!(tokens["unit"], "tokens");
        assert!((tokens["minute"].as_f64().unwrap() - 0.0151125).abs() < 1e-12);
        let seconds = speech_price(
            "bytedance-seed/seed-audio-1-5",
            &json!({"prompt": "0", "completion": "0.0025"}),
        )
        .unwrap();
        assert_eq!(seconds["unit"], "seconds");
        assert!((seconds["minute"].as_f64().unwrap() - 0.15).abs() < 1e-12);
        let bytes = speech_price(
            "fish-audio/s3-pro",
            &json!({"prompt": "0.00001", "completion": "0"}),
        )
        .unwrap();
        assert_eq!(bytes["unit"], "bytes");
        assert_eq!(bytes["input"], 0.00001);
        assert!((bytes["minute"].as_f64().unwrap() - 0.009).abs() < 1e-12);
        // A priced fish-audio output rate keeps the reviewed unit rules.
        assert!(speech_price(
            "fish-audio/s3-pro",
            &json!({"prompt": "0.00001", "completion": "0.00002"})
        )
        .is_none());
        assert!(speech_price("demo/unknown", &json!({"prompt": 0.001, "completion": 0})).is_none());
        assert!(speech_price(
            "demo/free",
            &json!({"prompt": 0, "completion": 0, "request": 1})
        )
        .is_none());
        assert!(speech_price(
            "demo/free",
            &json!({"prompt": 0, "completion": 0, "request": "0"})
        )
        .is_some());
        assert!(speech_price("demo/free", &json!({"prompt": -1, "completion": 0})).is_none());
        assert!(speech_price("demo/free", &json!({"prompt": ".5", "completion": 0})).is_none());
        assert!(speech_price("demo/free", &json!({"completion": 0})).is_none());
    }


    #[test]
    fn sample_urls_accept_only_reviewed_provider_hosts() {
        let fish = json!({
            "samples": [
                {"audio": "http://platform.r2.fish.audio/task/one.mp3"},
                {"audio": "https://user:pass@platform.r2.fish.audio/task/one.mp3"},
                {"audio": "https://platform.r2.fish.audio:8443/task/one.mp3"},
                {"audio": "https://platform.r2.fish.audio.example.org/task/one.mp3"},
                {"audio": "https://cdn.fish.audio/task/one.mp3?private=123"},
            ],
            "state": "trained",
        });
        assert_eq!(
            sample_url("api-fish", &fish).as_deref(),
            Some("https://cdn.fish.audio/task/one.mp3?private=123")
        );
        assert_eq!(
            sample_url("api-fish", &json!({"samples": [{"audio": "https://assets.fish.audio/a.mp3"}]})).as_deref(),
            Some("https://assets.fish.audio/a.mp3")
        );
        assert!(sample_url("api-fish", &json!({"samples": [], "state": "ready"})).is_none());
        assert!(sample_url(
            "api-fish",
            &json!({"samples": [{"audio": "https://cdn.fish.audio/a.mp3"}], "dmca_taken_down": true})
        )
        .is_none());
        assert!(sample_url(
            "api-fish",
            &json!({"samples": [{"audio": "https://cdn.fish.audio/a.mp3"}], "state": "failed"})
        )
        .is_none());
        assert!(sample_url("api-openrouter", &json!({"preview_url": "https://cdn.elevenlabs.io/a.mp3"}))
            .is_none());

        assert_eq!(
            sample_url(
                "api-elevenlabs",
                &json!({"voice_id": "two", "preview_url": "https://storage.googleapis.com/eleven-public-prod/voices/two/demo.mp3"})
            )
            .as_deref(),
            Some("https://storage.googleapis.com/eleven-public-prod/voices/two/demo.mp3")
        );
        assert_eq!(
            sample_url(
                "api-elevenlabs",
                &json!({"voice_id": "two", "preview_url": "https://api.elevenlabs.io/v1/voices/two/previews/audio"})
            )
            .as_deref(),
            Some("https://api.elevenlabs.io/v1/voices/two/previews/audio")
        );
        assert!(sample_url(
            "api-elevenlabs",
            &json!({"voice_id": "two", "preview_url": "https://api.elevenlabs.io/v1/voices/other/previews/audio"})
        )
        .is_none());
        assert!(sample_url(
            "api-elevenlabs",
            &json!({"preview_url": "https://storage.googleapis.com/other/voices/two/demo.mp3"})
        )
        .is_none());
        assert!(sample_url(
            "api-elevenlabs",
            &json!({"preview_url": "https://cdn.elevenlabs.io.example.org/a.mp3"})
        )
        .is_none());
        assert!(sample_url(
            "api-elevenlabs",
            &json!({"preview_url": format!("https://cdn.elevenlabs.io/{}", "a".repeat(4096))})
        )
        .is_none());
        assert_eq!(
            sample_url(
                "api-elevenlabs",
                &json!({"preview_url": "https://eleven-public-prod.storage.googleapis.com/voices/two/demo.mp3"})
            )
            .as_deref(),
            Some("https://eleven-public-prod.storage.googleapis.com/voices/two/demo.mp3")
        );
    }

    #[test]
    fn openrouter_metadata_flags_batch_and_default_voices() {
        assert!(openrouter_default_voice_model("fish-audio/s3-pro:free"));
        assert!(openrouter_default_voice_model("qwen/qwen-audio-3.1-tts-next"));
        assert!(openrouter_default_voice_model("bytedance-seed/seed-audio-1-0"));
        assert!(!openrouter_default_voice_model("google/gemini-3.8-flash-tts"));
        assert_eq!(
            openrouter_unavailable_reason("google/gemini-3.8-flash-tts:batch", true),
            Some("Batch only · unavailable in live calls")
        );
        assert_eq!(
            openrouter_unavailable_reason("demo/a", false),
            Some("No compatible voice published")
        );
        assert_eq!(openrouter_unavailable_reason("demo/a", true), None);
        assert_eq!(openrouter_unavailable_reason("fish-audio/s3-pro:free", false), None);
    }

    #[test]
    fn preview_ready_requires_a_flagged_saved_voice() {
        let (_dir, catalog) = temp_catalog();
        let value = manifest(
            "fish-secret",
            json!([
                {"id": "one", "name": "One", "group": "Mine", "preview": true},
                {"id": "bad", "name": "Bad", "group": "Mine"},
            ]),
            json!(["s2-pro"]),
        );
        write_manifest(&catalog, "api-fish", &value);
        assert!(catalog.preview_ready("api-fish", "fish-secret", "one"));
        assert!(!catalog.preview_ready("api-fish", "fish-secret", "bad"));
        assert!(!catalog.preview_ready("api-fish", "", "one"));
        assert!(!catalog.preview_ready("api-elevenlabs", "eleven-secret", "one"));
        assert!(!catalog.preview_ready("api-openrouter", SPEECH_PUBLIC_KEY, "one"));
        assert!(!catalog.preview_ready("api-fish", "fish-secret", &"a".repeat(41)));
    }
    #[test]
    fn speech_catalog_validates_saved_manifests() {
        let (_dir, catalog) = temp_catalog();
        let value = manifest(
            "fish-secret",
            json!([{"id": "voice_1", "name": "Demo", "group": "Mine"}]),
            json!(["drama-3"]),
        );
        write_manifest(&catalog, "api-fish", &value);
        let loaded = catalog.get("api-fish", "fish-secret").unwrap();
        assert_eq!(loaded["voices"][0]["name"], "Demo");
        assert_eq!(loaded["models"][0], "drama-3");
        assert!(loaded.get("account").is_none());
        assert!(loaded.get("version").is_none());
        // The cache is per provider, matching the JS private Map.
        assert!(catalog.get("api-fish", "rotated-key").is_some());
        // A fresh instance re-reads and re-validates the saved manifest.
        let reopened = SpeechCatalog::new(_dir.path());
        assert_eq!(reopened.get("api-fish", "fish-secret").unwrap()["voices"][0]["name"], "Demo");
    }

    #[test]
    fn speech_catalog_rejects_wrong_account_and_unsafe_shapes() {
        let (_dir, catalog) = temp_catalog();
        let value = manifest(
            "right-key",
            json!([{"id": "voice_1", "name": "Demo"}]),
            json!(["drama-3"]),
        );
        write_manifest(&catalog, "api-fish", &value);
        assert!(catalog.get("api-fish", "wrong-key").is_none());
        catalog.forget("api-fish");

        let (_dir, catalog) = temp_catalog();
        let mut value = manifest(
            "right-key",
            json!([{"id": "voice_1", "name": "Demo"}]),
            json!(["drama-3"]),
        );
        value["version"] = json!(2);
        write_manifest(&catalog, "api-fish", &value);
        assert!(catalog.get("api-fish", "right-key").is_none());

        let (_dir, catalog) = temp_catalog();
        let value = manifest(
            "right-key",
            json!([{"id": "sk-secret", "name": "Demo"}]),
            json!(["drama-3"]),
        );
        write_manifest(&catalog, "api-fish", &value);
        assert!(catalog.get("api-fish", "right-key").is_none());

        let (_dir, catalog) = temp_catalog();
        let value = manifest(
            "right-key",
            json!([{"id": "voice_1", "name": "Demo"}]),
            json!(["bad model"]),
        );
        write_manifest(&catalog, "api-fish", &value);
        assert!(catalog.get("api-fish", "right-key").is_none());

        let (_dir, catalog) = temp_catalog();
        fs::write(catalog.file("api-fish").unwrap(), b"{not json").unwrap();
        assert!(catalog.get("api-fish", "right-key").is_none());
    }

    #[test]
    fn speech_catalog_router_uses_the_public_key_and_pairs_models() {
        let (_dir, catalog) = temp_catalog();
        let value = manifest(
            SPEECH_PUBLIC_KEY,
            json!([{"id": "en-US:Demo.1", "model": "demo/a", "name": "Demo"}]),
            json!(["demo/a"]),
        );
        write_manifest(&catalog, SPEECH_ROUTER, &value);
        let loaded = catalog.get(SPEECH_ROUTER, "").unwrap();
        assert_eq!(loaded["voices"][0]["model"], "demo/a");

        let (_dir, catalog) = temp_catalog();
        let value = manifest(
            SPEECH_PUBLIC_KEY,
            json!([{"id": "en-US:Demo.1", "name": "Demo"}]),
            json!(["demo/a"]),
        );
        write_manifest(&catalog, SPEECH_ROUTER, &value);
        assert!(catalog.get(SPEECH_ROUTER, "").is_none());

        let (_dir, catalog) = temp_catalog();
        let value = manifest(
            SPEECH_PUBLIC_KEY,
            json!([{"id": "sk-secret", "model": "demo/a", "name": "Demo"}]),
            json!(["demo/a"]),
        );
        write_manifest(&catalog, SPEECH_ROUTER, &value);
        assert!(catalog.get(SPEECH_ROUTER, "").is_none());
    }

    #[test]
    fn speech_catalog_files_and_cache_lifecycle() {
        let (_dir, catalog) = temp_catalog();
        assert_eq!(
            catalog.file("api-other").unwrap_err().to_string(),
            "Unknown speech provider."
        );
        assert!(SpeechCatalog::in_memory().file("api-fish").is_err());
        let path = catalog.file("api-fish").unwrap();
        assert!(path.ends_with("voices-api-fish.json"));
        let value = manifest("fish-key", json!([]), json!([]));
        write_manifest(&catalog, "api-fish", &value);
        assert!(path.exists());
        assert!(catalog.get("api-fish", "fish-key").is_some());
        catalog.forget("api-fish");
        assert!(!path.exists());
        assert!(catalog.get("api-fish", "fish-key").is_none());
        assert!(catalog.get("api-elevenlabs", "").is_none());
    }
}