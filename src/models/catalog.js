import { SOV_OMNI } from './sov-omni.js';

// Catalog for the built-in duplex runtime and optional external model downloads.
// Figures marked vramEstimateMb are estimates; real measurements live in data/model-benchmarks.json.
export const LANGUAGES = ['de', 'en', 'es', 'fr', 'ja', 'ko', 'pt', 'ru', 'zh'];
// Which voice architecture a model can actually serve (control/docs/PIPELINES.md):
// a full-duplex speech-to-speech model drives the semi-full-duplex path; an
// ASR/TTS/text-brain component is only useful inside the 3-layer cascade.
export const PIPELINES = ['semi-full-duplex', 'cascade'];
const S2S = ['semi-full-duplex'];
const CASCADE = ['cascade'];
const HF_HARU = 'sakasegawa/Haru-4B-GGUF';
const MOSHI_MIMI = { name: '../moshi-common/mimi-e351c8d8-125.gguf', remote: 'mimi-e351c8d8-125.gguf', repo: 'Codes4Fun/moshi-common', size: 347236032, sha256: '7e0c9ced83cbd035f70b82f1c5602673083fcccec006ea29f48d2e32c60ec697' };
const MOSHI_SPM = { name: '../moshi-common/tokenizer_spm_32k_3.model', remote: 'tokenizer_spm_32k_3.model', repo: 'Codes4Fun/moshi-common', size: 552778, sha256: '78d4336533ddc26f9acf7250d7fb83492152196c6ea4212c841df76933f18d2d' };
const capabilities = { fullDuplex: true, voiceCloning: true, characterCards: true, german: true, streaming: true, bargeIn: true, interruption: true };
const haru = (id, quant, file, size, sha256, vramEstimateMb) => ({
  id, label: `Haru-4B ${quant}`, short: `Haru ${quant}`, family: 'Haru-4B', backend: 'speechcpp',
  repo: HF_HARU, dir: `Haru-4B-${quant}`, file, size, files: [{ name: file, size, sha256 }],
  quantization: quant, languages: LANGUAGES, vramEstimateMb, license: 'Apache-2.0', capabilities, pipelines: S2S,
  support: { status: 'supported', reason: 'speech.cpp 0.12.0 worker protocol 4 on Vulkan.' },
});
export const DEFAULT_S2S_MODEL_ID = 'haru-q6';

export function migrateS2sModelId(id) {
  return ['haru-q4', 'haru-q5', 'haru-q8', 'haru-torch'].includes(id) ? DEFAULT_S2S_MODEL_ID : id;
}

export const CATALOG = [
  haru(DEFAULT_S2S_MODEL_ID, 'Q6_K', 'Haru-4B-Q6_K.gguf', 5605707520, '8db05e86acca046bc183d4e30fbda22ac775ba4767ae5a10bcd0d48f8d7db793', 8200),
  {
    id: 'saturn', label: 'Saturn-Duplex-5B-DE', short: 'Saturn DE', family: 'Saturn', backend: 'external',
    repo: 'keyvan-ai/Saturn-Duplex-5B-DE', quantization: 'bf16', languages: ['de', 'en'], vramEstimateMb: 12000,
    license: 'CC-BY-NC-ND-4.0', capabilities, pipelines: S2S,
    support: {
      status: 'blocked',
      reason: 'Gated model. Files are ~11.8 GB bf16 before runtime overhead; the published GGUF path uses a Linux-only custom kernel, not speech.cpp. Licence is non-commercial and no-derivatives. Not exposed until a Windows runtime and a fitting quantized file are verified.',
    },
  },
  {
    id: 'personaplex', label: 'NVIDIA PersonaPlex 7B', short: 'PersonaPlex', family: 'PersonaPlex', backend: 'moshi',
    tool: 'personaplex', root: 'moshi', context: 1000, dir: 'moshi/Codes4Fun/personaplex-7b-v1-q4_k-GGUF',
    repo: 'Codes4Fun/personaplex-7b-v1-q4_k-GGUF', quantization: 'Q4_K', languages: ['en'], vramEstimateMb: 5300,
    license: 'NVIDIA Open Model License', pipelines: S2S,
    capabilities: { fullDuplex: true, voiceCloning: true, characterCards: false, german: false, streaming: true, bargeIn: true, interruption: true },
    files: [
      { name: 'model-q4_k.gguf', size: 4709929856, sha256: '73c4eb247740a48eebe5319ef767669dc8a06fd333b152a6cd6e12bacb64553d' },
      { name: 'personaplex-config.json', size: 959, sha256: '1b215765f6aafc6ef2592dadefcd8ad39c8b56d6eda25242be301b4af36b986a' },
      MOSHI_MIMI, MOSHI_SPM,
    ],
    support: {
      status: 'supported',
      reason: 'moshi.cpp 0.8.0 on Vulkan. Live duplex measured 12.49 frames/s over 20 s and 12.42 frames/s over 90 s on the RTX 5070 with 0 underruns; the -b mode is unreliable (7.6-18.6 frames/s on the same build) and is not used. ~5 GB VRAM. Voice cloning uses a WAV reference; the published .gguf voice presets crash the Vulkan build. English only, one short system prompt instead of a character card, no transcript.',
    },
  },
  {
    id: 'moshika', label: 'Kyutai Moshika 7B', short: 'Moshika', family: 'Moshika', backend: 'moshi',
    tool: 'moshi-sts', root: 'moshi', context: 1000, dir: 'moshi/Codes4Fun/moshika-q4_k-GGUF',
    repo: 'Codes4Fun/moshika-q4_k-GGUF', quantization: 'Q4_K', languages: ['en'], vramEstimateMb: 5300,
    license: 'CC-BY-4.0', pipelines: S2S,
    capabilities: { fullDuplex: true, voiceCloning: false, characterCards: false, german: false, streaming: true, bargeIn: true, interruption: true },
    files: [
      { name: 'model-q4_k.gguf', size: 4325341344, sha256: 'db334ee3b86136fadc05bdce4ff9f956d7b819f74b7920e34dbcdd2334c95248' },
      { name: 'config.json', size: 951, sha256: 'b87dd9156e4b705f7397b111bd6738850e91c92a560ee33c6d9081330d216caa' },
      MOSHI_MIMI, MOSHI_SPM,
    ],
    support: {
      status: 'experimental',
      reason: 'moshi.cpp 0.8.0 on Vulkan. Live duplex measured 12.46 frames/s over 20 s with 0 underruns, so it keeps pace with the 12.5 frames/s clock but has no endurance test beyond that. English only, no voice prompt, no character card. Haru remains the model for German calls.',
    },
  },
  {
    id: 'moshiko', label: 'Kyutai Moshiko 7B (BF16 download)', short: 'Moshiko', family: 'Moshiko', backend: 'moshi',
    tool: 'moshi-sts', root: 'moshi', context: 1000, dir: 'moshi/kyutai/moshiko-pytorch-bf16',
    repo: 'kyutai/moshiko-pytorch-bf16', revision: '2bfc9ae6e89079a5cc7ed2a68436010d91a3d289',
    quantization: 'Q4_K', moshiQuantize: 'q4_k', languages: ['en'], vramEstimateMb: 8192,
    manualDownload: true,
    license: 'CC-BY-4.0', pipelines: S2S,
    capabilities: { fullDuplex: true, voiceCloning: false, characterCards: false, german: false, streaming: true, bargeIn: true, interruption: true },
    files: [
      { name: 'model.safetensors', size: 15375500136, sha256: '5b835c664f3830bf453808cbca9bfbcc9de332c328cc01cbffdfbaba2a8838a7' },
      { name: 'tokenizer-e351c8d8-checkpoint125.safetensors', size: 384644900, sha256: '09b782f0629851a271227fb9d36db65c041790365f11bbe5d3d59369cf863f50' },
      { name: 'tokenizer_spm_32k_3.model', size: 552778, sha256: '78d4336533ddc26f9acf7250d7fb83492152196c6ea4212c841df76933f18d2d' },
    ],
    support: { status: 'experimental', reason: '15.8 GB BF16 download · English only\nFirst load builds a Q4_K cache · CC BY 4.0\nExperimental · Live performance unmeasured' },
  },
  {
    id: 'minicpm-o', label: 'MiniCPM-o 4.5', short: 'MiniCPM-o', family: 'MiniCPM-o', backend: 'external',
    repo: 'openbmb/MiniCPM-o-4_5', quantization: 'bf16/int4', languages: LANGUAGES, vramEstimateMb: 16000,
    license: 'Apache-2.0', capabilities, pipelines: S2S,
    support: {
      status: 'blocked',
      reason: 'Requires the MiniCPM-o runtime with its audio encoder/decoder and ~18 GB bf16 weights; no verified Windows 12 GB quantized full-duplex runtime.',
    },
  },
  SOV_OMNI,
];
export function modelById(id) { return CATALOG.find((m) => m.id === id) ?? null; }
export function isUsable(model) { return ['supported', 'experimental'].includes(model?.support?.status); }
export function isDownloadable(model) { return isUsable(model) || model?.support?.status === 'download-only'; }
export function supportsPipeline(model, pipeline) { return (model?.pipelines ?? []).includes(pipeline); }
export function pipelineLabel(pipeline) { return pipeline === 'cascade' ? 'the 3-layer cascade' : pipeline === 'semi-full-duplex' ? 'the semi-full-duplex pipeline' : String(pipeline); }
// Shared by the bridge and the tests so the rejection text cannot drift.
export function ensurePipeline(model, pipeline) {
  if (!PIPELINES.includes(pipeline)) throw new Error('Unknown pipeline. Use semi-full-duplex or cascade.');
  if (!supportsPipeline(model, pipeline)) throw new Error(`${model?.label ?? 'This model'} does not support ${pipelineLabel(pipeline)}.`);
  return pipeline;
}
