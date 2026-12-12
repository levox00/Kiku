// Helpers for the control bridge routes in setup/studio-host.mjs. They keep
// the HTTP wiring thin and make the endpoint contracts testable without Discord.
import { ensure } from './store.js';
import { PRESETS, bondAfterIdle } from './brain.js';

export function gpuStats(gpu) {
  return gpu ? { used: gpu.used, total: gpu.total, free: gpu.free, util: gpu.util, temp: gpu.temp ?? null } : null;
}

// Structured companion to the human-readable status strings.
export function modelState({ health = null, manager = null } = {}) {
  const active = health?.active ?? manager?.current?.() ?? {};
  return {
    id: active.id ?? null,
    label: active.label ?? null,
    loaded: !!manager?.client,
    switching: !!manager?.switching,
    loading: !!manager?.switching && !manager?.client,
    lastError: manager?.lastError ?? null,
    gpu: health?.gpu ?? manager?.gpu ?? null,
  };
}

// The control bar describes the bot globally, including a separate voice preview.
export function controlCallStatus(live, preview = null) {
  const current = live.status('', '');
  if (current.inCall || !preview || preview.aborted) return current;
  return {...current,inCall:true,ready:false,voiceChannel:'Voice preview',conversation:'Voice preview',state:'Preview',guildId:preview.guildId,channelId:preview.channelId,canJoin:false};
}

export function personalityView(store, scope = '@bot') {
  const s = cleanScope(scope);
  const p = store.prefs(s);
  const history = store.personalityHistory(s).map((row) => ({
    id: row.id, updated: row.updated, mode: row.body?.mode ?? p.mode, summary: personalitySummary(row.body),
  }));
  return { scope: s, mode: p.mode, stable: p.stable ?? {}, adaptive: p.adaptive ?? {}, adaptiveMeta: p.adaptiveMeta ?? {}, mood: p.mood ?? null, bond: p.bond ? bondAfterIdle(p.bond) : null, presets: Object.keys(PRESETS), history };
}

// POST /api/personality: only mode/stable go through store.personality; mood
// goes through setMood so its own validation (label/note/energy/warmth) applies.
export function applyPersonality(store, patch = {}, scope = '@bot') {
  const s = cleanScope(scope);
  const next = {};
  if (Object.hasOwn(patch, 'mode')) {
    ensure(['manual', 'adaptive', 'hybrid'].includes(patch.mode), 'Unknown personality mode. Use manual, adaptive or hybrid.');
    next.mode = patch.mode;
  }
  if (Object.hasOwn(patch, 'stable')) {
    ensure(patch.stable && typeof patch.stable === 'object' && !Array.isArray(patch.stable), 'Stable personality must be an object of fields.');
    next.stable = patch.stable;
  }
  ensure(Object.keys(next).length || Object.hasOwn(patch, 'mood'), 'Nothing to change. Send mode, stable or mood.');
  if (Object.keys(next).length) store.personality(s, next);
  if (Object.hasOwn(patch, 'mood')) store.setMood(s, patch.mood);
  return personalityView(store, s);
}

export function revertPersonality(store, id, scope = '@bot') {
  const s = cleanScope(scope);
  ensure(typeof id === 'string' && id.length > 0 && id.length <= 64, 'A history id is required.');
  store.revertPersonality(s, id);
  return personalityView(store, s);
}

function cleanScope(scope) {
  const s = String(scope ?? '@bot').trim();
  ensure(s.length >= 1 && s.length <= 64, 'Invalid scope.');
  return s;
}

function personalitySummary(body = {}) {
  const parts = [body.mode ?? 'manual'];
  for (const [k, v] of Object.entries({ ...(body.stable ?? {}), ...(body.adaptive ?? {}) })) if (v) parts.push(`${k}: ${String(v).slice(0, 40)}`);
  return parts.join(' · ').slice(0, 200);
}
