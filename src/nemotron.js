import { readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';

export const NEMOTRON_BACKEND = 'nemotron-stream';
export const NEMOTRON_ID = 'asr-nemotron35-stream';
export const NEMOTRON_GAP_LIMIT_MS = 2000;

export function nemotronRuntime(root, env = process.env) {
  const dir = join(root, '.venv-nemotron');
  const python = join(dir, 'Scripts', 'python.exe');
  const worker = join(root, 'setup', 'nemotron_asr.py');
  const device = String(env.KIKU_NEMOTRON_DEVICE || 'auto').toLowerCase();
  if (!['auto', 'cpu', 'cuda'].includes(device)) return null;
  try {
    if (!statSync(python).isFile() || !statSync(worker).isFile() ||
        readFileSync(join(dir, 'kiku-runtime.txt'), 'utf8').trim() !== 'nemotron-1') return null;
  } catch { return null; }
  return { python, worker, device };
}

export function nemotronArgs(runtime, model, language, wav = null) {
  let code = 'en';
  try {
    const value = typeof language === 'function' ? language() : language;
    if (['de', 'auto'].includes(value)) code = value;
  } catch {}
  const args = ['-I', '-B', '-X', 'utf8', '-u', runtime.worker, '--model', model,
    '--device', runtime.device, '--language', code];
  if (wav) args.push('--wav', wav);
  return args;
}

// Bound each estimate to the actual stream. A slow worker must not be able
// to re-offer a draft after newer speech has already reached the host.
export function observeNemotronAudio(state, pcm, offset) {
  for (let at = 0; at + 1 < pcm.length; at += 960) {
    const end = Math.min(at + 960, pcm.length - pcm.length % 2);
    let power = 0;
    for (let i = at; i < end; i += 2) power += pcm.readInt16LE(i) ** 2;
    if (power > (end - at) / 2 * (32768 * .008) ** 2) {
      state.lastVoiceMs = (offset + end) / 48;
    }
  }
}
