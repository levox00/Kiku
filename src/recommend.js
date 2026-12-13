// Rank a snapshot of the Studio roster. No probes, downloads, model loads,
// preference updates or access to transcripts happen in this module.
import { CATALOG, LANGUAGES, isUsable } from './models/catalog.js';
import { DEFAULT_DIALOG_ID } from './models/text-catalog.js';

const CASCADE = ['asr', 'dialog', 'tts'];
const ROLE = { asr:'ASR', dialog:'dialog', tts:'TTS', s2s:'speech-to-speech' };
const NERVE = new Set(['asr-nemotron35-stream', DEFAULT_DIALOG_ID, 'tts-voxcpm2']);
const PROFILES = ['balanced', 'responsive', 'voice', 'gaming'];
const VOICE_MODES = ['any', 'design', 'reference', 'both'];
const nonnegative = n => Number.isFinite(n) && n >= 0;
const positive = n => Number.isFinite(n) && n > 0;
const nativeAsr = m => m.id === 'asr-nemotron35-stream' || m.backend === 'nemotron-stream';
const label = m => m.label || m.id;
const gb = mb => mb < 1024 ? `${mb} MiB` : `${(mb / 1024).toFixed(1)} GiB`;

export function modelRole(m) {
  const role = m?.role ?? m?.pipelineRole;
  if (role) return role;
  const c = m?.capabilities ?? {};
  if (c.asr || c.speechToText) return 'asr';
  if (c.tts || c.textToSpeech) return 'tts';
  if (c.fullDuplex || c.speechToSpeech) return 's2s';
  // A background memory builder has an explicit 'brain' role.
  if (c.brain || c.textGeneration || c.llm) return 'dialog';
  return null;
}

function memoryBudget(gpu, reserve, profile) {
  const util = gpu?.util ?? gpu?.utilization;
  const utilization = nonnegative(util) && util <= 100 ? util : null;
  const busy = utilization !== null && utilization >= 85;
  const margin = profile === 'gaming' ? (busy ? 3072 : 2048) : 0;
  const reserveMb = Math.max(margin, nonnegative(Number(reserve)) ? Math.ceil(Number(reserve)) : 0);
  const freeMb = nonnegative(gpu?.free) && (gpu.total == null || (positive(gpu.total) && gpu.free <= gpu.total))
    ? Math.floor(gpu.free) : null;
  const usableMb = freeMb === null ? null : Math.max(0, freeMb - reserveMb);
  return {freeMb, reserveMb, usableMb, utilization, pressure:busy || (usableMb !== null && usableMb <= 1024)};
}

// Budget conservatively for startup. No credit for other models a user might
// unload. A zero estimate for native Nemotron denotes explicitly selected CPU.
function estimate(m) {
  if (!nonnegative(m.vramEstimateMb)) return null;
  const mb = Math.ceil(m.vramEstimateMb);
  if (nativeAsr(m) && mb > 0) return Math.max(mb, 2350);
  if (m.id === 'tts-voxcpm2') return Math.max(mb, 6656);
  return mb;
}

function installedModel(m, installed) {
  if (typeof installed === 'function') return !!installed(m);
  if (installed instanceof Set) return installed.has(m.id);
  if (Array.isArray(installed)) return installed.includes(m.id);
  return m.installed ?? (m.loaded === true);
}

function supportedLanguages(m, language) {
  // A partial legacy roster can lack a languages list. Preserve its explicit
  // language if present. Never combine disjoint language sets under Auto.
  const allowed = m.languages ?? [m.language && m.language !== 'auto' ? m.language : 'en'];
  return LANGUAGES.filter(code => (language === 'auto' || code === language)
    && (!m.language || m.language === 'auto' || code === m.language)
    && (allowed.includes(code) || (code === 'de' && m.capabilities?.german === true)));
}

// Normalize distinct measures into bounded ranking hints. Throughput and RTF
// are not additive latency estimates. Do not copy raw benchmark records, which
// can contain private transcripts, paths and hardware identifiers.
function performance(m, role) {
  const b = m.benchmark ?? {};
  if (role === 'dialog' && positive(b.tokensPerSecond)) {
    return {speed:b.tokensPerSecond / (25 + b.tokensPerSecond), text:`${b.tokensPerSecond.toFixed(1)} tok/s`};
  }
  if ((role === 'tts' || role === 's2s') && positive(b.firstAudioMs)) {
    return {speed:500 / (500 + b.firstAudioMs), text:`${Math.round(b.firstAudioMs)} ms first audio`};
  }
  if (role !== 'dialog' && positive(b.rtf)) {
    return {speed:1 / (1 + b.rtf), text:`RTF ${b.rtf.toFixed(2)}`};
  }
  return null;
}

function modeMatches(mode, design, reference) {
  return mode === 'any' || (mode === 'design' && design) || (mode === 'reference' && reference)
    || (mode === 'both' && design && reference);
}

function scorePart(part, profile) {
  const {m, cost, extraMb, benchmark, design, reference} = part;
  const active = m.active === true;
  const isVoice = part.role === 'tts' || part.role === 's2s';
  const streaming = m.capabilities?.streaming === true;
  const nerve = NERVE.has(m.id);
  // A missing speed test is neutral. Only Responsive can give a benchmark
  // enough weight to dominate an otherwise comparable active component.
  const speed = benchmark ? benchmark.speed - 0.5 : 0;
  const status = m.support?.status === 'supported' ? 3 : 0;
  switch (profile) {
    case 'responsive':
      // A file transcription's RTF does not measure turn-end latency. A
      // streaming recognizer can do much of the work while the user speaks.
      return speed * (part.role === 'asr' ? 30 : 100)
        + (streaming ? 12 : 0) + (nerve ? 6 : 0) + (m.loaded ? 3 : 0) + status;
    case 'voice':
      return (isVoice ? (m.id === 'tts-voxcpm2' ? 80 : 0) + (design ? 24 : 0) + (reference ? 24 : 0)
        + (cost > 0 ? 12 : 0) + (m.id === 'tts-qwen-1.7b' ? 10 : 0) : 0)
        + (active ? 8 : 0) + (nerve ? 5 : 0) + status;
    case 'gaming':
      // Account for ongoing GPU work even for already-resident weights.
      return -((cost ?? 65536) + (extraMb ?? 65536)) / 128 + (active ? 1 : 0)
        + (m.id === DEFAULT_DIALOG_ID ? 3 : 0) + speed * 3;
    default:
      return (active ? 60 : 0) + (nerve ? 12 : 0) + (m.loaded ? 3 : 0) + status + speed * 8;
  }
}

function describePart({m, role, installed, extraMb, benchmark, design, reference}) {
  const details = [!installed ? 'Download needed' : m.configurationIssue ? 'Set up voice' :
    m.loaded ? 'Loaded' : m.active ? 'Selected' : 'Installed'];
  if (design) details.push('Voice Design');
  if (reference) details.push('Reference audio');
  if (nativeAsr(m)) details.push('Streaming · solo');
  else if (role === 'asr' && m.capabilities?.streaming === false) details.push('Segmented');
  if (benchmark) details.push(benchmark.text);
  return {id:m.id, role, label:label(m), extraMb, detail:details.join(' · ')};
}

function rationale(option, profile, budget) {
  const {parts, ready, benchmarkCount, languages, remainingMb} = option;
  if (!ready) return option.blockers[0].slice(0,165);
  const voice = parts.at(-1);
  const coverage = languages.includes('en') && languages.includes('de') ? 'English and German' : languages.join(', ').toUpperCase();
  const headroom = remainingMb === null ? 'No additional VRAM required.' : `${gb(remainingMb)} left after reserve.`;
  switch (profile) {
    case 'responsive':
      return benchmarkCount
        ? `Uses local speed tests for ${benchmarkCount} of ${parts.length} components. Also considers streaming and loaded models.`
        : 'No speed tests for this option. Prefers streaming, loaded models and the Nerve defaults.';
    case 'voice':
      return voice.design && voice.reference ? 'Supports both Voice Design and Reference audio on the same model.'
        : 'Prioritizes voice controls and GPU synthesis where available. Listen to a sample to judge speech quality.';
    case 'gaming':
      return `Prioritizes lower GPU use. Target reserve ${budget.reserveMb} MiB. ${headroom}`;
    default:
      if (parts.length === 3 && parts.every(p => NERVE.has(p.m.id))) {
        return `Kiku Nerve combines streaming recognition and a customizable voice. ${coverage}. ${headroom}`;
      }
      return `${coverage}. Prioritizes compatible selections and installed models. ${headroom}`;
  }
}

function explain(choice, anchor, language) {
  const {parts, vramEstimateMb} = choice;
  const labels = parts.map(p => `${ROLE[p.role]} ${label(p.m)}`).join(' + ');
  const count = parts.filter(p => p.m.loaded).length;
  const reason = count === parts.length
    ? parts.length === 1 ? 'already loaded and needs no extra VRAM' : 'all three layers are already loaded and need no extra VRAM'
    : [count ? `${count} of 3 components are already loaded` : '',
      vramEstimateMb === null ? '' : `${gb(vramEstimateMb)} additional VRAM`].filter(Boolean).join(', ');
  return [`${language === 'de' ? 'German-capable ' : ''}${labels}.`, reason && reason + '.',
    anchor && `Based on your choice of ${label(anchor)}.`, ...choice.blockers].filter(Boolean).join(' ');
}

export function recommend({
  gpu = null, catalog = CATALOG, installed, pipeline = 'semi-full-duplex', language = 'en',
  preferred = null, reserveMb = 0, profile = 'balanced', speakers = 'solo', installedOnly = false,
  voiceMode = 'any', gpuVoiceOnly = false,
} = {}) {
  const cascade = pipeline === 'cascade';
  const roles = cascade ? CASCADE : ['s2s'];
  const budget = memoryBudget(gpu, reserveMb, profile);
  const stats = {considered:0, fitting:0};
  const base = {kind:cascade ? 'cascade' : 'single', profile, language, budget, stats};
  const empty = (why, blockers = [why]) => ({...base, models:[], vramEstimateMb:0, why, blockers, choices:[]});
  if (!cascade && pipeline !== 'semi-full-duplex') return empty('Unknown pipeline. Use semi-full-duplex or cascade.');
  if (!PROFILES.includes(profile) || !VOICE_MODES.includes(voiceMode) || !['solo','group'].includes(speakers))
    return empty('Choose a supported profile, voice mode and speaker count.');
  if (language !== 'auto' && !LANGUAGES.includes(language)) return empty('Select a supported language or Auto.');

  const rows = new Map(roles.map(role => [role, []]));
  const rejected = new Map(roles.map(role => [role, new Set()]));
  const anchor = preferred && catalog.find(m => m?.id === preferred && roles.includes(modelRole(m)) && m.pipelines?.includes(pipeline));
  if (preferred && !anchor) return empty('The pinned model is not currently usable in this pipeline. Clear the pin or switch pipelines.');
  const seen = new Set();
  for (const m of catalog) {
    const role = modelRole(m);
    if (!m?.id || !rows.has(role) || !m.pipelines?.includes(pipeline) || seen.has(m.id)) continue;
    if (m.manualSelection && m.id !== preferred) continue;
    if (anchor && modelRole(anchor) === role && m.id !== preferred) continue;
    seen.add(m.id);
    const issues = rejected.get(role);
    if ((m.support && !isUsable(m)) || m.backend === 'external') {
      issues.add('Choose a supported local model.');
      continue;
    }
    const local = installedModel(m, installed);
    if (installedOnly && !local) {
      issues.add('Install a compatible model or include downloads.');
      continue;
    }
    if (m.runtimeReady === false) {
      issues.add('Install the missing runtime shown in Models.');
      continue;
    }
    if (nativeAsr(m) && speakers === 'group') {
      issues.add('Native Nemotron supports one microphone. Choose Parakeet v3 for a group.');
      continue;
    }
    const languages = supportedLanguages(m, language);
    if (!languages.length) {
      issues.add('Check the language and individual model overrides.');
      continue;
    }
    const cost = estimate(m);
    const design = !!m.capabilities?.voiceDesign;
    const reference = !!m.capabilities?.voiceCloning;
    if (role === 'tts' || role === 's2s') {
      if (gpuVoiceOnly && (!(cost > 0) || m.deviceLabel === 'CPU')) {
        issues.add('Choose a GPU voice or disable the GPU voice filter.');
        continue;
      }
      if (!modeMatches(voiceMode, design, reference)) {
        issues.add('Change the voice mode filter or choose a voice with the required controls.');
        continue;
      }
    }
    const part = {m, role, cost, extraMb:m.loaded ? 0 : cost, installed:local, languages, design, reference,
      benchmark:performance(m, role)};
    part.score = scorePart(part, profile);
    rows.get(role).push(part);
  }

  const missing = roles.filter(role => !rows.get(role).length);
  if (missing.length) {
    const reasons = [...new Set(missing.flatMap(role => [...rejected.get(role)]))];
    const why = `No usable ${missing.map(role => ROLE[role]).join(' or ')} model matches. ${anchor ? 'Try clearing the pin.' : reasons[0] ?? 'Check the model library.'}`;
    return empty(why, reasons.length ? reasons : [why]);
  }

  let minimum = Infinity;
  const ranked = [];
  function consider(parts) {
    const languages = parts[0].languages.filter(code => parts.every(p => p.languages.includes(code)));
    if (!languages.length) return;
    stats.considered++;
    const known = parts.reduce((total, p) => total + (p.extraMb ?? 0), 0);
    const needed = parts.some(p => p.extraMb === null) ? null : known;
    minimum = Math.min(minimum, known);
    if (budget.usableMb !== null && known > budget.usableMb) return;

    const blockers = [];
    const confirmed = needed !== null && (budget.usableMb !== null || parts.every(p => p.cost === 0));
    if (confirmed) stats.fitting++;
    if (needed === null) blockers.push('A VRAM estimate is unknown, so fit cannot be confirmed.');
    else if (!confirmed) blockers.push('Free GPU memory is unknown, so fit cannot be confirmed. Refresh the GPU reading.');
    const downloads = parts.filter(p => !p.installed);
    if (downloads.length) blockers.push(`Install ${downloads.map(p => label(p.m)).join(', ')} in Models before using this setup.`);
    const issue = parts.find(p => p.m.configurationIssue);
    if (issue) blockers.push(`Open Voices and finish setting up a preset for ${label(issue.m)}.`);
    const remainingMb = confirmed && budget.usableMb !== null ? budget.usableMb - needed : null;
    // Break otherwise equal group recognizer choices in favor of Studio's
    // multilingual Parakeet v3 preset instead of whichever entry came first.
    const score = parts.reduce((total, p) => total + p.score, 0)
      + (languages.includes('en') && languages.includes('de') ? 4 : 0)
      + (speakers === 'group' && parts[0].m.id === 'asr-parakeet-v3' ? 1 : 0);
    ranked.push({parts, languages, score, confirmed, downloads:downloads.length, blockers, remainingMb,
      ready:blockers.length === 0, selected:parts.every(p => p.m.active === true && (cascade || !!p.m.loaded)),
      vramEstimateMb:needed, benchmarkCount:parts.filter(p => p.benchmark).length});
  }

  if (cascade) {
    for (const asr of rows.get('asr')) for (const dialog of rows.get('dialog'))
      for (const tts of rows.get('tts')) consider([asr, dialog, tts]);
  } else {
    for (const m of rows.get('s2s')) consider([m]);
  }
  if (!stats.considered) return empty('No shared language. Check the languages selected for speech recognition, conversation and voice.');
  if (!ranked.length) {
    const need = minimum + budget.reserveMb - budget.freeMb;
    return empty(`No usable setup fits the free VRAM after reserve. Free at least ${need} MiB or choose a lighter setup.`);
  }

  // Never replace a runnable combination with a download, an unconfigured
  // voice or a speculative fit. Array.sort retains catalog order on ties.
  ranked.sort((a,b) => b.ready - a.ready || b.confirmed - a.confirmed || a.blockers.length - b.blockers.length
    || a.downloads - b.downloads || b.score - a.score);
  const top = ranked[0];
  const shortlist = ranked.slice(0,3);
  // Avoid three interchangeable variants of the same role when a similarly
  // ranked, ready stack could also show another recognizer, voice or dialogue.
  if (cascade && shortlist[2]?.ready) {
    const other = ranked.slice(2).find(c => c.ready && c.score >= shortlist[2].score - 4
      && c.parts.some((p,i) => top.parts[i] === shortlist[1].parts[i] && p !== top.parts[i]));
    if (other) shortlist[2] = other;
  }
  const choices = shortlist.map(choice => ({
    models:choice.parts.map(p => p.m.id), vramEstimateMb:choice.vramEstimateMb, remainingMb:choice.remainingMb,
    ready:choice.ready, selected:choice.selected, why:rationale(choice, profile, budget),
    languages:choice.languages, benchmarkCount:choice.benchmarkCount, blockers:choice.blockers,
    parts:choice.parts.map(describePart),
  }));
  return {...base, models:choices[0].models, vramEstimateMb:top.vramEstimateMb,
    why:explain(top, anchor, language), blockers:top.blockers, choices};
}
