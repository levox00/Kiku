import { createHash } from 'node:crypto';
import { existsSync, readFileSync, statSync } from 'node:fs';
import { isAbsolute, join } from 'node:path';

export const LAB = 'kiku-lab';
function read(path) {
  if (statSync(path).size > 1024 * 1024) throw new Error('Invalid Lab metadata.');
  return JSON.parse(readFileSync(path, 'utf8'));
}

// Only the fixed, user-installed local worker is executable. Catalog entries
// and control requests select IDs, never paths, flags or Python modules.
export function labVoice(pick, python) {
  const local = process.env.LOCALAPPDATA;
  if (!local || !isAbsolute(local)) throw new Error('Kiku Lab requires local Windows storage.');
  const folder = join(local, 'Kiku', 'Lab');
  const script = join(folder, 'call.py');
  if (!existsSync(script) || !python || !existsSync(python))
    throw new Error('Install the Kiku Lab call worker and Python runtime or select another voice.');
  const {model, voice, budget} = pick ?? {};
  if (typeof model !== 'string' || !/^[a-zA-Z0-9][a-zA-Z0-9-]{0,63}$/.test(model) ||
      typeof voice !== 'string' || !['4','6','8'].includes(budget))
    throw new Error('Invalid Kiku Lab selection.');
  let entry;
  try {
    const rows = read(join(folder, 'catalog.json')).models.filter(row => row.id === model);
    if (rows.length === 1) entry = rows[0];
  } catch { /* Missing or unreadable local catalog. */ }
  if (entry?.kind !== 'voice' || entry.calls !== true || entry.ready !== true || entry.reference === false ||
      !entry.name?.startsWith('Kiku ') || !Array.isArray(entry.presets) || !entry.presets.length)
    throw new Error('This Kiku Lab build is unavailable for calls. Select another voice.');
  let preset, revision = "";
  if (entry.customReference === true && /^ref-[0-9a-f]{32}$/.test(voice)) {
    try {
      const dir = join(folder, 'references', voice);
      const meta = read(join(dir, 'metadata.json'));
      if (meta.id === voice && statSync(join(dir, 'codes.npy')).isFile()) {
        preset = meta.name;
        revision = createHash('sha256').update(JSON.stringify([meta.sha256,meta.transcript])).digest('hex');
      }
    } catch { /* Keep the saved voice unavailable until the user replaces it. */ }
  } else if (/^[0-6]$/.test(voice)) {
    preset = entry.presets.find(row => row.id === voice)?.name;
  }
  if (!preset || typeof preset !== 'string') throw new Error('Select an available Kiku Lab preset or recording.');
  const limit = entry.budget === false ? '6' : budget;
  const label = [entry.name, preset, ...(entry.budget === false ? [] : [limit + ' GiB'])].join(' · ');
  const peak = entry.budget === false ? entry.stats?.vram?.[1] : Number(limit);
  const vramEstimateMb = Number.isFinite(peak) && peak > 0 ? Math.ceil(peak * 1024) : null;
  const roles = ['dialog','brain'].filter(role=>Array.isArray(entry.sharedRoles) && entry.sharedRoles.includes(role));
  return {name:'Kiku Lab', vramEstimateMb, revision, roles, python, args:['-I','-B',script,model,voice,limit], label,
    selection:{model,voice,budget:limit}};
}

export function labEnv() {
  const keys = /^(PATH|SYSTEMROOT|WINDIR|USERPROFILE|APPDATA|LOCALAPPDATA|TEMP|TMP|PROGRAMDATA|PROGRAMFILES|COMSPEC|PATHEXT|NUMBER_OF_PROCESSORS|PROCESSOR_ARCHITECTURE)$/i;
  return Object.fromEntries(Object.entries(process.env).filter(([key]) => keys.test(key)));
}

// A Lab reply is bounded by the local audio decoder's 96-frame window.
// Retry a capped phrase as shorter parts, never play truncated output.
export async function* labPhrases(text, render, valid) {
  const queue = text.trim().split(/\s+/);
  while (queue.length && valid()) {
    let count = Math.min(7,queue.length);
    let pcm;
    while (count) {
      const phrase = queue.slice(0,count).join(' ');
      if (phrase.length <= 52 || count === 1) {
        if (phrase.length > 200 || /<\||\|>/.test(phrase)) throw new Error('Unsupported Kiku Lab phrase.');
        pcm = await render(phrase);
        if (!valid()) return;
        if (pcm) break;
      }
      count = Math.floor(count / 2);
    }
    if (!pcm) throw new Error('Kiku Lab could not finish this phrase. Try a different preset.');
    queue.splice(0,count);
    yield pcm;
  }
}
