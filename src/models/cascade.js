// Real cascade components for the model roster. These are not ModelManager
// speech.cpp models: ASR runs on speech.cpp, dialog/brain on llama.cpp and TTS
// on Piper. Nothing here copies weights; each entry reports its real path and
// runtime status so the UI can show what is installed and loaded.
import { existsSync, readdirSync } from 'node:fs';
import { basename, join } from 'node:path';
import { LANGUAGES } from './catalog.js';

const ASR_MODEL = 'parakeet-tdt-0.6b-v3:q8_0';
const DIALOG_MODEL = 'Qwen3.5-4B-heretic-Q8_0';
const BRAIN_MODEL = 'Qwen3.5-2B-Q8_0';
const TTS_MODEL = 'de_DE-thorsten-medium.onnx';
const DIALOG_PORT = 8081;
const BRAIN_PORT = 8082;

// Depth-limited walk of the speech.cpp cache: the hash folder is chosen by the
// runtime, so only the GGUF name is matched.
export function findAsrGguf(dir, { readdir = readdirSync, exists = existsSync, match = () => true, depth = 4 } = {}) {
  if (!dir || depth < 0) return null;
  let entries;
  try { entries = readdir(dir, { withFileTypes: true }); } catch { return exists(dir) && match(dir) ? dir : null; }
  const files = [];
  for (const entry of entries) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) { const found = findAsrGguf(path, { readdir, exists, match, depth: depth - 1 }); if (found) files.push(found); }
    else if (/\.gguf$/i.test(entry.name) && /parakeet/i.test(entry.name) && /tdt/i.test(entry.name) && /0\.6b/i.test(entry.name) && match(path)) files.push(path);
  }
  return files.sort((a, b) => (/q8_0/i.test(b) ? 1 : 0) - (/q8_0/i.test(a) ? 1 : 0))[0] ?? null;
}

async function llamaHealthy(port, fetchImpl) {
  if (!fetchImpl || !port) return false;
  try {
    const res = await fetchImpl(`http://127.0.0.1:${port}/health`, { signal: AbortSignal.timeout?.(1500) });
    return !!res?.ok;
  } catch { return false; }
}

const sameModel = (configured, name) => {
  const value = String(configured ?? '').trim().toLowerCase();
  const wanted = String(name ?? '').trim().toLowerCase();
  if (!value || !wanted) return false;
  return value === wanted || basename(value) === basename(wanted) || value.endsWith('/' + wanted) || value.endsWith('\\' + wanted);
};

export async function cascadeComponents({ root = process.cwd(), env = process.env, settings = {}, exists = existsSync, readdir = readdirSync, fetchImpl = globalThis.fetch, piperExe = '' } = {}) {
  const localAppData = env.LOCALAPPDATA || (env.USERPROFILE ? join(env.USERPROFILE, 'AppData', 'Local') : '');
  const speechModels = localAppData ? join(localAppData, 'speech.cpp', 'models') : '';
  const asrPath = speechModels ? findAsrGguf(speechModels, { readdir, exists,
    match: path => /-q8_0\.gguf$/i.test(path) }) : null;
  const modelsDir = join(root, 'Brain_Cascade_Starter', 'models');
  const dialogPath = join(modelsDir, 'dialog', DIALOG_MODEL + '.gguf');
  const brainPath = join(modelsDir, 'brain', BRAIN_MODEL + '.gguf');
  const ttsPath = join(modelsDir, 'tts', TTS_MODEL);
  const ttsConfig = ttsPath + '.json';
  const piperReady = !!piperExe && (/[\\/]/.test(piperExe) ? exists(piperExe) : true);
  const [dialogUp, brainUp] = await Promise.all([llamaHealthy(DIALOG_PORT, fetchImpl), llamaHealthy(BRAIN_PORT, fetchImpl)]);
  const installed = (path) => !!path && exists(path);
  const support = (ok, reason) => ok ? { status: 'supported', reason } : { status: 'missing', reason };

  const entries = [
    {
      id: 'cascade-asr', label: 'Parakeet TDT 0.6B v3', short: 'Parakeet', role: 'asr', backend: 'speech.cpp',
      quantization: 'q8_0', languages: ['de', 'en', 'multi'], pipelines: ['cascade'], vramEstimateMb: 0,
      capabilities: { asr: true, streaming: false, multilingual: true },
      installed: installed(asrPath), loaded: false, active: sameModel(settings.cascadeAsrModel, ASR_MODEL),
      path: asrPath,
      support: support(installed(asrPath), installed(asrPath) ? 'Found in the speech.cpp model cache.' : 'Not found under %LOCALAPPDATA%\\speech.cpp\\models.'),
    },
    {
      id: 'cascade-dialog', label: 'Qwen3.5 4B Heretic (dialog)', short: 'Qwen 4B', role: 'dialog', backend: 'llama.cpp',
      quantization: 'Q8_0', languages: LANGUAGES, pipelines: ['cascade'], vramEstimateMb: 4600,
      capabilities: { text: true, chat: true },
      installed: installed(dialogPath), loaded: false, active: false,
      path: dialogPath,
      support: support(installed(dialogPath), installed(dialogPath) ? (dialogUp ? 'A server responds on port ' + DIALOG_PORT + '; its model identity is not verified.' : 'The configured dialog server is not running.') : 'Dialog GGUF is missing from Brain_Cascade_Starter/models/dialog.'),
    },
    {
      id: 'cascade-brain', label: 'Qwen3.5 2B (brain)', short: 'Qwen 2B', role: 'brain', backend: 'llama.cpp',
      quantization: 'Q8_0', languages: LANGUAGES, pipelines: ['cascade'], vramEstimateMb: 0,
      capabilities: { text: true, reasoning: true },
      installed: installed(brainPath), loaded: false, active: false,
      path: brainPath,
      support: support(installed(brainPath), installed(brainPath) ? (brainUp ? 'A server responds on port ' + BRAIN_PORT + '; its model identity is not verified.' : 'The configured brain server is not running.') : 'Brain GGUF is missing from Brain_Cascade_Starter/models/brain.'),
    },
    {
      id: 'cascade-tts', label: 'Thorsten German (Piper)', short: 'Thorsten', role: 'tts', backend: 'piper',
      quantization: 'onnx-medium', languages: ['de'], pipelines: ['cascade'], vramEstimateMb: 0,
      capabilities: { tts: true },
      installed: installed(ttsPath) && installed(ttsConfig), loaded: false, active: sameModel(settings.cascadeTtsModel, TTS_MODEL),
      path: ttsPath,
      support: support(installed(ttsPath) && installed(ttsConfig), installed(ttsPath) && installed(ttsConfig) ? 'Piper binary: ' + (piperReady ? 'found' : 'not found') + '.' : 'Piper voice or its .json config is missing from Brain_Cascade_Starter/models/tts.'),
    },
  ];
  return entries.map((entry) => ({ ...entry, component: true }));
}

// One roster without duplicates: manager models first, cascade components after.
export function mergeModelRoster(models = [], components = []) {
  const seen = new Set();
  const out = [];
  for (const row of [...models, ...components]) {
    if (!row?.id || seen.has(row.id)) continue;
    seen.add(row.id);
    out.push(row);
  }
  return out;
}
