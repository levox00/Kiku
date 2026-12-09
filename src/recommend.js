// Pure model recommendation for the machine the bot is running on.
// Inputs are live GPU telemetry, the catalog (pipelines/capabilities/
// vramEstimateMb) and which models are installed; no filesystem or process
// access, so it is cheap to test and safe to expose over the bridge.
import { CATALOG } from './models/catalog.js';

const ROLE_ORDER = ['asr', 'dialog', 'tts'];
const ROLE_LABEL = { asr: 'ASR', dialog: 'dialog', tts: 'TTS' };
const vram = (m) => Number(m?.vramEstimateMb) || 0;
const usable = (m) => !!m && m.runtimeReady !== false && !['blocked', 'unsupported', 'missing'].includes(m?.support?.status);
const supports = (m, pipeline) => (m?.pipelines ?? []).includes(pipeline);
const statusRank = (m) => m?.support?.status === 'supported' ? 2 : m?.support?.status === 'experimental' ? 1 : 0;
const gb = (mb) => `${(mb / 1024).toFixed(1)} GB`;
const freeVram = (gpu) => Number.isFinite(Number(gpu?.free)) ? Number(gpu.free) : null;
const fits = (mb, free) => free === null || mb <= free;
const loaded = (m) => m?.loaded === true;
// A loaded model already occupies its VRAM; only the rest counts as a new requirement.
const runs = (m, free) => loaded(m) || fits(vram(m), free);
const neededVram = (models) => models.reduce((n, m) => n + (loaded(m) ? 0 : vram(m)), 0);
const isInstalled = (m, installed) => typeof installed === 'function' ? !!installed(m) : installed instanceof Set ? installed.has(m.id) : Array.isArray(installed) ? installed.includes(m.id) : !!m?.installed;
const speaks = (m, language) => !language || (m?.languages ?? []).includes(language) || (language === 'de' && m?.capabilities?.german === true);

// A model's role in the cascade. Explicit metadata wins; capability flags are
// the fallback so a fixture catalog only needs the flags it really has.
export function modelRole(m) {
  const explicit = m?.role ?? m?.pipelineRole;
  if (explicit) return explicit;
  const c = m?.capabilities ?? {};
  if (c.asr || c.speechToText) return 'asr';
  if (c.tts || c.textToSpeech) return 'tts';
  // A text LLM in the voice cascade is the dialog layer; a background builder declares role 'brain' explicitly.
  if (c.brain || c.textGeneration || c.llm) return 'dialog';
  if (c.fullDuplex || c.speechToSpeech) return 's2s';
  return null;
}

export function recommend({ gpu = null, catalog = CATALOG, installed = [], pipeline = 'semi-full-duplex', language = 'en', preferred = null, reserveMb = 0 } = {}) {
  const available = freeVram(gpu);
  const reserve = Number.isFinite(Number(reserveMb)) ? Math.max(0, Number(reserveMb)) : 0;
  const free = available === null ? null : Math.max(0, available - reserve);
  if (pipeline === 'cascade') return recommendCascade({ catalog, installed, free, language, preferred });
  if (pipeline !== 'semi-full-duplex') return { kind: 'single', models: [], vramEstimateMb: 0, why: `Unknown pipeline "${pipeline}". Use semi-full-duplex or cascade.` };
  const pool = catalog.filter((m) => usable(m) && supports(m, 'semi-full-duplex') && runs(m, free));
  if (!pool.length) return { kind: 'single', models: [], vramEstimateMb: 0, why: free === null ? 'No usable semi-full-duplex model is in the catalog.' : `No usable semi-full-duplex model fits the ${gb(free)} of free VRAM on this PC.` };
  // Never trade the user's language away for a bigger model.
  const german = language === 'de' && pool.some((m) => speaks(m, language));
  const candidates = german ? pool.filter((m) => speaks(m, language)) : pool;
  const best = candidates
    .map((m) => ({ m, score: (m.id === preferred ? 1e9 : 0) + (m.active ? 1e8 : 0) + (isInstalled(m, installed) ? 1e6 : 0) + statusRank(m) * 1e5 + vram(m) }))
    .sort((a, b) => b.score - a.score)[0].m;
  const installedBest = isInstalled(best, installed);
  const why = `${best.label} is a recommended ${german ? 'German-capable ' : ''}semi-full-duplex model ${installedBest ? 'installed' : 'available'} on this PC: ${loaded(best) ? 'it is already loaded, so it needs no extra VRAM' : `it needs about ${gb(vram(best))}${free === null ? '' : ` of the ${gb(free)} usable free VRAM`}`}${installedBest ? '' : ' (install it first)'}.${free === null ? ' Free GPU memory is unknown, so fit cannot be confirmed.' : ''}`;
  return { kind: 'single', models: [best.id], vramEstimateMb: loaded(best) ? 0 : vram(best), why };
}

function recommendCascade({ catalog, installed, free, language, preferred }) {
  const pool = catalog.filter((m) => usable(m) && supports(m, 'cascade'));
  // The user's last deliberate choice is an anchor, not permission to silently
  // switch to another model. A failed fit is reported with an explanation.
  const anchor = preferred ? pool.find((m) => m.id === preferred && ROLE_ORDER.includes(modelRole(m))) : null;
  if (preferred && !anchor) return { kind: 'cascade', models: [], vramEstimateMb: 0, why: 'The selected model is not currently usable in the conversation cascade.' };
  const byRole = {};
  for (const role of ROLE_ORDER) byRole[role] = pool.filter((m) => modelRole(m) === role && runs(m, free) && (!anchor || modelRole(anchor) !== role || m.id === anchor.id));
  const missing = ROLE_ORDER.filter((role) => !byRole[role].length);
  if (missing.length) {
    return { kind: 'cascade', models: [], vramEstimateMb: 0, why: `No ${missing.map((r) => ROLE_LABEL[r]).join(' or ')} model supporting the 3-layer cascade is available${free === null ? '' : ` and fits the ${gb(free)} of free VRAM`}. Add the missing component to the catalog to run the cascade.` };
  }
  let best = null;
  for (const asr of byRole.asr) for (const dialog of byRole.dialog) for (const tts of byRole.tts) {
    const combo = [asr, dialog, tts];
    const needed = neededVram(combo);
    if (!fits(needed, free)) continue;
    const score = combo.filter((m) => m.active).length * 1e11
      + combo.filter((m) => isInstalled(m, installed)).length * 1e9
      + combo.filter((m) => speaks(m, language)).length * 1e7
      + combo.reduce((n, m) => n + statusRank(m), 0) * 1e6
      + combo.reduce((n, m) => n + vram(m), 0); // tie-break only, not a quality guarantee
    if (!best || score > best.score) best = { score, combo, needed };
  }
  if (!best) return { kind: 'cascade', models: [], vramEstimateMb: 0, why: `The smallest complete cascade needs more than the ${gb(free)} of free VRAM on this PC.` };
  const [asr, dialog, tts] = best.combo;
  const already = best.combo.filter(loaded).length;
  const where = free === null ? '' : ` of the ${gb(free)} usable free VRAM`;
  const fit = already === 3
    ? 'all three layers are already loaded and need no extra VRAM'
    : free === null
      ? 'free GPU memory is unknown, so fit cannot be confirmed'
      : already
      ? `${already} of 3 components are already loaded, so only the rest is reserved and all three layers fit together`
      : 'all three layers fit together';
  return {
    kind: 'cascade',
    models: [asr.id, dialog.id, tts.id],
    vramEstimateMb: best.needed,
    why: `ASR ${asr.label} + dialog ${dialog.label} + TTS ${tts.label} need about ${gb(best.needed)}${where}; ${fit}.${anchor ? ` Based on your choice of ${anchor.label}.` : ''} Estimates are not a performance guarantee.`,
  };
}
