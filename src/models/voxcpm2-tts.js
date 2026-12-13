import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { resamplePcm16 } from '../cascade.js';
import { safeChildEnv } from '../safe-child-env.js';

// The same pinned checkpoint handles design and transcript-free cloning.
// The native LlamaTokenizerFast loader needs only data, no remote Python code.
export const VOXCPM2 = {
  id: 'tts-voxcpm2', voiceId: 'voxcpm2', label: 'VoxCPM2', role: 'tts', component: true,
  backend: 'voxcpm2', repo: 'openbmb/VoxCPM2', dir: 'tts/VoxCPM2',
  revision: '7936080b41163874f38610f46f438e2c0757f9fd', quantization: 'bf16', license: 'Apache-2.0',
  languages: ['de', 'en', 'es', 'fr', 'ja', 'ko', 'pt', 'ru', 'zh'], pipelines: ['cascade'],
  vramEstimateMb: 6656, capabilities: { tts: true, voiceCloning: true, voiceDesign: true, streaming: true },
  files: [
    {name:'config.json',size:4336,sha256:'405f0dcd92f7feba6011ed4eac5c8d4f74cba9712f07fd5cfa3063bbdd95402c'},
    {name:'special_tokens_map.json',size:1632,sha256:'068594063e37662c02b21acf42ebb334ef6a74fb810e68a2368f88f08351de76'},
    {name:'tokenizer.json',size:3676772,sha256:'f8984687e4a92a3503d521396d454b7d68e9fdaab2a0288eb3536c7c1aa4bc20'},
    {name:'tokenizer_config.json',size:5059,sha256:'e78a3ebb48a0b9437efd1823b6b726c823da89e49dd8bcc90c02419d9baa772b'},
    {name:'audiovae.pth',size:376951122,sha256:'94b5d51e107e0507d4acc976cfdadb64edd6fd06d1f751dadbf2fd1594274bf1'},
    {name:'model.safetensors',size:4580080592,sha256:'f7f964cfa9da23653baec6e6f7750719977ad944ed9f95fe52fe3a620506891d'},
  ],
  support: {status:'experimental', reason:'CUDA with BF16 support. Stream a designed voice or select an authorized reference recording.'},
};

export const VOXCPM2_DEFAULT_PROMPT = 'A warm, expressive adult female voice with clear diction and a relaxed conversational pace';

function openWorker(voices) {
  if (voices.worker && voices.workerModel !== VOXCPM2.voiceId) voices.stopWorker();
  if (voices.worker) return voices.worker;
  const proc = voices.spawnImpl(voices.voxPython, [
    '-u', join(voices.root, 'setup', 'voxcpm2_worker.py'),
    join(voices.root, 'models', VOXCPM2.dir), String(VOXCPM2.vramEstimateMb),
  ], {stdio: ['pipe', 'pipe', 'pipe'], windowsHide: true, env: safeChildEnv()});
  voices.worker = proc;
  voices.workerModel = VOXCPM2.voiceId;
  voices.workerDevice = null;
  voices.workerErrorTail = '';
  voices.workerLines = createInterface({input: proc.stdout});
  proc.stderr.on('data', data => {
    if (voices.worker === proc) voices.workerErrorTail = (voices.workerErrorTail + String(data)).slice(-600);
  });
  proc.once('exit', () => {
    if (voices.worker !== proc) return;
    voices.worker = null;
    voices.workerDevice = null;
    voices.workerLines?.close();
    voices.workerLines = null;
  });
  // stdin can report a late EPIPE after a normal worker shutdown.
  proc.stdin.on('error', () => {});
  proc.on('error', () => {});
  return proc;
}

// Use the same single-flight queue as the other TTS backends. A cancelled
// consumer exits immediately. The next request waits for the worker's ACK.
export async function* streamVoxCPM2(voices, {text, language='auto', prompt, path, signal}) {
  if (signal?.aborted) throw new Error('aborted');
  if (language !== 'auto' && !VOXCPM2.languages.includes(language)) throw new Error('Unsupported VoxCPM2 language.');
  const previous = voices.workerQueue.catch(() => {});
  const slot = Promise.withResolvers();
  voices.workerQueue = previous.then(() => slot.promise);
  let wake = Promise.withResolvers();
  let cancel;
  const abort = () => { cancel?.(); wake.resolve(); };
  signal?.addEventListener('abort', abort, {once:true});
  try {
    await Promise.race([previous, wake.promise]);
    if (signal?.aborted) throw new Error('aborted');
    const proc = openWorker(voices);
    const lines = voices.workerLines;
    const id = ++voices.workerRequestId;
    const request = {id, text, language, ...(path ? {path} : {prompt: prompt?.trim() || VOXCPM2_DEFAULT_PROMPT})};
    const chunks = [];
    let finished = false, cancelling = false, error, count = 0, bytes = 0, timer;
    const finish = (failure, discardWorker = false) => {
      if (finished) return;
      finished = true;
      clearTimeout(timer);
      lines.off('line', onLine);
      proc.off('exit', exited);
      proc.off('error', failed);
      proc.stdin.off('error', failed);
      if (voices.workerPendingCancel === stopped) voices.workerPendingCancel = null;
      if (failure) { error = failure; chunks.length = 0; }
      if (discardWorker && voices.worker === proc) voices.stopWorker();
      wake.resolve();
      slot.resolve();
    };
    const stopped = () => finish(new Error('VoxCPM2 worker stopped.'));
    const failed = () => finish(new Error('VoxCPM2 worker failed. Check the installed runtime.'), true);
    const exited = () => {
      const last = voices.workerErrorTail.trim().split(/\r?\n/).at(-1);
      finish(new Error(last?.startsWith('VoxCPM2: ') ? last.slice(0, 240) : 'VoxCPM2 stopped. Check CUDA, memory and the installed runtime.'));
    };
    const onLine = line => {
      try {
        const msg = JSON.parse(line);
        if (msg.id !== id) return;
        if (msg.error) return finish(new Error(String(msg.error).slice(0, 240)));
        if (msg.done) return finish(count || cancelling ? null : new Error('VoxCPM2 returned no audio.'));
        if (cancelling) return;
        if (msg.seq !== count || msg.rate !== 48000 || typeof msg.pcm !== 'string') throw new Error();
        const pcm = Buffer.from(msg.pcm, 'base64');
        bytes += pcm.length;
        if (!pcm.length || pcm.length % 2 || bytes > 48000 * 2 * 90) throw new Error();
        count++;
        voices.workerDevice = 'cuda:0';
        chunks.push(resamplePcm16(pcm, msg.rate, voices.sampleRate));
        wake.resolve();
      } catch {
        finish(new Error('Invalid VoxCPM2 audio stream.'), true);
      }
    };
    cancel = () => {
      if (finished || cancelling) return;
      cancelling = true;
      chunks.length = 0;
      clearTimeout(timer);
      timer = setTimeout(failed, 3000);
      try { proc.stdin.write(JSON.stringify({id, cancel:true}) + '\n'); } catch { failed(); }
    };
    voices.workerPendingCancel = stopped;
    proc.once('exit', exited);
    proc.once('error', failed);
    proc.stdin.once('error', failed);
    lines.on('line', onLine);
    timer = setTimeout(() => finish(new Error('VoxCPM2 timed out.'), true), 180000);
    try { proc.stdin.write(JSON.stringify(request) + '\n'); } catch { failed(); }
    for (;;) {
      if (signal?.aborted) throw new Error('aborted');
      if (error) throw error;
      if (chunks.length) yield chunks.shift();
      else if (finished) return;
      else {
        await wake.promise;
        wake = Promise.withResolvers();
      }
    }
  } finally {
    signal?.removeEventListener('abort', abort);
    if (cancel) cancel();
    else slot.resolve();
  }
}
