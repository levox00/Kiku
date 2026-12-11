import { LANGUAGES } from './models/catalog.js';
// Validated knobs for /api/power. They are persisted in
// data/companion-studio/control-settings.json next to idleUnloadMinutes and
// callIdleMinutes, and applied to ModelManager (enforceHeadroom/chooseFit).
// Defaults match the values the manager used before these settings existed.
export const LANGUAGE_MODES = ['auto', ...LANGUAGES];
const DIALOG_GPU_LAYERS = [12, 22, 26, 99];
const DIALOG_BACKENDS = ['auto','cpu','cuda','vulkan'];
export const POWER_LIMITS = {
  idleUnloadMinutes: [0, 240],
  callIdleMinutes: [0, 240],
  vramReserveMb: [0, 8192],
  minFreeVramMb: [0, 8192],
  pressureUtilPercent: [0, 100],
  pressureFreeVramMb: [0, 65536],
  pressureHits: [1, 10],
  restoreHits: [1, 10],
  downgradeCooldownMs: [0, 3600000],
  restoreCooldownMs: [0, 3600000],
};
const LABELS = {
  idleUnloadMinutes: 'Idle unload minutes', callIdleMinutes: 'Call idle minutes', vramReserveMb: 'VRAM reserve (MiB)',
  minFreeVramMb: 'Minimum free VRAM (MiB)', pressureUtilPercent: 'Pressure GPU load (%)', pressureFreeVramMb: 'Pressure free VRAM (MiB)',
  pressureHits: 'Pressure hits before downgrade', restoreHits: 'Calm hits before restore',
  downgradeCooldownMs: 'Downgrade cooldown (ms)', restoreCooldownMs: 'Restore cooldown (ms)',
};
const SNOWFLAKE = /^\d{17,20}$/;
const MAX_LISTEN_IDS = 50;
const storedString = (value, fallback, max) => typeof value === 'string' && value.length <= max ? value : fallback;
const storedIds = (value) => Array.isArray(value) ? [...new Set(value.map((v) => String(v ?? '').trim()).filter((v) => SNOWFLAKE.test(v)))].slice(0, MAX_LISTEN_IDS) : [];
function validatedIds(value) {
  if (!Array.isArray(value)) throw new Error('Listening user IDs must be a list.');
  const ids = [...new Set(value.map((v) => String(v ?? '').trim()).filter(Boolean))];
  if (ids.length > MAX_LISTEN_IDS) throw new Error(`At most ${MAX_LISTEN_IDS} listening user IDs are allowed.`);
  for (const id of ids) if (!SNOWFLAKE.test(id)) throw new Error('Every listening user ID must be a 17-20 digit Discord ID.');
  return ids;
}
const clampInt = (value, [min, max]) => {
  const n = Math.round(Number(value));
  return Number.isFinite(n) && n >= min && n <= max ? n : null;
};
// raw = control-settings.json, fallback = the manager's current values.
export function powerSettings(raw = {}, fallback = {}) {
  const pick = (key, def) => {
    if (!Object.hasOwn(raw, key)) return def;
    const n = clampInt(raw[key], POWER_LIMITS[key]);
    return n === null ? def : n;
  };
  return {
    idleUnloadMinutes: pick('idleUnloadMinutes', 15),
    callIdleMinutes: pick('callIdleMinutes', 5),
    autoDowngrade: typeof raw.autoDowngrade === 'boolean' ? raw.autoDowngrade : (typeof fallback.autoDowngrade === 'boolean' ? fallback.autoDowngrade : true),
    asrSidecar: typeof raw.asrSidecar === 'boolean' ? raw.asrSidecar : false,
    targetUserId: typeof raw.targetUserId === 'string' && (raw.targetUserId.trim() === '' || SNOWFLAKE.test(raw.targetUserId.trim())) ? raw.targetUserId.trim() : '',
    listenAll: typeof raw.listenAll === 'boolean' ? raw.listenAll : true,
    listenUserIds: storedIds(raw.listenUserIds),
    languageMode: LANGUAGE_MODES.includes(raw.languageMode) ? raw.languageMode : 'auto',
    dialogBackend: DIALOG_BACKENDS.includes(raw.dialogBackend) ? raw.dialogBackend : 'auto',
    dialogGpuLayers: DIALOG_GPU_LAYERS.includes(raw.dialogGpuLayers) ? raw.dialogGpuLayers : 99,
    modelLanguages: raw.modelLanguages && typeof raw.modelLanguages === 'object' && !Array.isArray(raw.modelLanguages)
      ? Object.fromEntries(Object.entries(raw.modelLanguages).filter(([k, v]) => k && LANGUAGE_MODES.includes(v)).slice(0, 500))
      : {},
    // One architecture switch: duplex=true keeps Haru S2S, false is the
    // 3-layer cascade (default). cascadeEnabled mirrors it for older clients.
    duplex: typeof raw.duplex === 'boolean' ? raw.duplex : (typeof raw.cascadeEnabled === 'boolean' ? !raw.cascadeEnabled : false),
    cascadeEnabled: !(typeof raw.duplex === 'boolean' ? raw.duplex : (typeof raw.cascadeEnabled === 'boolean' ? !raw.cascadeEnabled : false)),
    cascadeAsrModel: storedString(raw.cascadeAsrModel, 'parakeet-tdt-0.6b-v3:q8_0', 120),
    cascadeDialogModel: storedString(raw.cascadeDialogModel, 'Qwen3.5-4B-heretic-Q8_0', 120),
    cascadeBrainModel: storedString(raw.cascadeBrainModel, 'Qwen3.5-2B-Q8_0', 120),
    cascadeTtsModel: storedString(raw.cascadeTtsModel, 'Brain_Cascade_Starter/models/tts/de_DE-thorsten-medium.onnx', 120),
    cascadeTtsVoice: storedString(raw.cascadeTtsVoice, '', 80),
    cascadeLanguage: LANGUAGE_MODES.includes(raw.cascadeLanguage) ? raw.cascadeLanguage : 'auto',
    vramReserveMb: pick('vramReserveMb', Number(fallback.vramReserveMb) || 512),
    minFreeVramMb: pick('minFreeVramMb', Number(fallback.minFreeVramMb) || 1024),
    pressureUtilPercent: pick('pressureUtilPercent', Number(fallback.pressureUtilPercent) || 90),
    pressureFreeVramMb: pick('pressureFreeVramMb', Number.isFinite(fallback.pressureFreeVramMb) ? fallback.pressureFreeVramMb : 2048),
    pressureHits: pick('pressureHits', Number(fallback.pressureHits) || 2),
    restoreHits: pick('restoreHits', Number(fallback.restoreHits) || 4),
    downgradeCooldownMs: pick('downgradeCooldownMs', Number.isFinite(fallback.downgradeCooldownMs) ? fallback.downgradeCooldownMs : 120000),
    restoreCooldownMs: pick('restoreCooldownMs', Number.isFinite(fallback.restoreCooldownMs) ? fallback.restoreCooldownMs : 60000),
  };
}
// Apply a POST body over the current settings. Unknown keys are ignored; a
// known key with an out-of-range value fails with a user-facing message.
export function mergePowerSettings(current = {}, patch = {}) {
  const next = { ...current };
  if (Object.hasOwn(patch, 'dialogBackend')) {
    if (!DIALOG_BACKENDS.includes(patch.dialogBackend)) throw new Error('Choose Auto, CPU, CUDA or Vulkan for the dialog runtime.');
    next.dialogBackend = patch.dialogBackend;
  }
  if (Object.hasOwn(patch, 'dialogGpuLayers')) {
    if (!DIALOG_GPU_LAYERS.includes(patch.dialogGpuLayers)) throw new Error('Choose 12, 22 or 26 layers, or full GPU offload.');
    next.dialogGpuLayers = patch.dialogGpuLayers;
  }
  if (Object.hasOwn(patch, 'autoDowngrade')) {
    if (typeof patch.autoDowngrade !== 'boolean') throw new Error('Auto-downgrade must be true or false.');
    next.autoDowngrade = patch.autoDowngrade;
  }
  if (Object.hasOwn(patch, 'asrSidecar')) {
    if (typeof patch.asrSidecar !== 'boolean') throw new Error('ASR side channel must be true or false.');
    next.asrSidecar = patch.asrSidecar;
  }
  if (Object.hasOwn(patch, 'targetUserId')) {
    const id = String(patch.targetUserId ?? '').trim();
    if (id && !SNOWFLAKE.test(id)) throw new Error('Discord user ID must be 17-20 digits, or empty.');
    next.targetUserId = id;
  }
  if (Object.hasOwn(patch, 'listenAll')) {
    if (typeof patch.listenAll !== 'boolean') throw new Error('Listen to everyone must be true or false.');
    next.listenAll = patch.listenAll;
  }
  if (Object.hasOwn(patch, 'listenUserIds')) next.listenUserIds = validatedIds(patch.listenUserIds);
  if (Object.hasOwn(patch, 'languageMode')) {
    if (!LANGUAGE_MODES.includes(patch.languageMode)) throw new Error(`Language must be auto or one of: ${LANGUAGES.join(', ')}.`);
    next.languageMode = patch.languageMode;
  }
  for (const [key, max] of [['cascadeAsrModel', 120], ['cascadeDialogModel', 120], ['cascadeBrainModel', 120], ['cascadeTtsModel', 120], ['cascadeTtsVoice', 80]]) {
    if (!Object.hasOwn(patch, key)) continue;
    const value = String(patch[key] ?? '').trim();
    if (value.length > max) throw new Error(`${key} must be at most ${max} characters.`);
    next[key] = value;
  }
  if (Object.hasOwn(patch, 'cascadeLanguage')) {
    if (!LANGUAGE_MODES.includes(patch.cascadeLanguage)) throw new Error(`Cascade language must be auto or one of: ${LANGUAGES.join(', ')}.`);
    next.cascadeLanguage = patch.cascadeLanguage;
  }
  if (Object.hasOwn(patch, 'cascadeEnabled')) {
    if (typeof patch.cascadeEnabled !== 'boolean') throw new Error('Cascade enabled must be true or false.');
    next.cascadeEnabled = patch.cascadeEnabled;
    next.duplex = !patch.cascadeEnabled;
  }
  if (Object.hasOwn(patch, 'duplex')) {
    if (typeof patch.duplex !== 'boolean') throw new Error('Duplex must be true or false.');
    next.duplex = patch.duplex;
    next.cascadeEnabled = !patch.duplex;
  }
  if (Object.hasOwn(patch, 'modelLanguages')) {
    const value = patch.modelLanguages;
    if (!value || typeof value !== 'object' || Array.isArray(value)) throw new Error('Per-model languages must be an object of modelId: language.');
    const out = {};
    for (const [key, v] of Object.entries(value)) {
      if (!key || key.length > 120) throw new Error('Invalid model id in per-model languages.');
      if (!LANGUAGE_MODES.includes(v)) throw new Error(`Language for ${key} must be auto or one of: ${LANGUAGES.join(', ')}.`);
      out[key] = v;
    }
    if (Object.keys(out).length > 500) throw new Error('Too many per-model language overrides (max 500).');
    next.modelLanguages = out;
  }
  for (const [key, [min, max]] of Object.entries(POWER_LIMITS)) {
    if (!Object.hasOwn(patch, key)) continue;
    const n = clampInt(patch[key], [min, max]);
    if (n === null) throw new Error(`${LABELS[key]} must be between ${min} and ${max}.`);
    next[key] = n;
  }
  return next;
}

// The language a model will actually answer in: an explicit per-model override,
// else the global mode ('auto' means follow the user).
export function effectiveLanguage(settings = {}, modelId = '') {
  const override = settings?.modelLanguages?.[modelId];
  if (override && override !== 'auto') return override;
  const mode = settings?.languageMode ?? 'auto';
  return mode === 'auto' ? 'auto' : mode;
}
